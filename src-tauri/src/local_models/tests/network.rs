use super::*;

#[test]
fn endpoint_policy_handles_normalized_ips_and_metadata() {
    for address in [
        "file:///etc/passwd",
        "http://x:y@host",
        "http://host/?api_key=token",
        "http://169.254.169.254",
        "http://169.254.170.2",
        "http://0xa9fea9fe",
        "http://metadata.google.internal.",
        "http://[::ffff:a9fe:a9fe]",
        "http://[fd00:ec2::254]",
        "http://100.100.100.200",
        "http://0.0.0.0",
        "http://[fe80::1]",
    ] {
        assert!(validate_endpoint_url(address).is_err(), "{address}");
    }
    for (address, expected) in [
        ("http://127.0.0.1:11434", EndpointScope::Loopback),
        ("http://[::1]", EndpointScope::Loopback),
        ("http://100.64.0.2", EndpointScope::Lan),
        ("http://172.16.3.2", EndpointScope::Lan),
        ("http://studio.local", EndpointScope::Lan),
        ("http://[fc01::5]", EndpointScope::Lan),
        ("https://models.example.com", EndpointScope::External),
    ] {
        assert_eq!(
            validate_endpoint_url(address).unwrap().scope,
            expected,
            "{address}"
        );
    }
    assert!(validate_endpoint_url("http://example.com")
        .unwrap()
        .warning
        .is_some());
}

#[test]
fn credentials_are_redacted_across_stream_frames_and_unicode_boundaries() {
    use crate::local_models::runner::Redactor;
    let mut redact = Redactor::new(Some("key-1234"));
    assert_eq!(redact.feed("🔒 key-1", false), "🔒 ");
    assert_eq!(redact.feed("234 and ke", false), "[redacted] and ");
    assert_eq!(redact.feed("ep", true), "keep");
    assert_eq!(redact.feed("key-1234", true), "[redacted]");
}

#[test]
fn builtin_host_can_be_disabled_and_moved_to_a_loopback_port() {
    use crate::local_models::hosts;
    let dir = Temp::new();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let input = |url: &str| LocalHostInput {
        id: Some(hosts::OLLAMA.into()),
        name: "ignored name".into(),
        runtime: LocalRuntime::Openai,
        url: url.into(),
        enabled: false,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    assert!(hosts::save_host_fixture(&state, input("https://models.example.com")).is_err());
    let host = hosts::save_host_fixture(&state, input("http://localhost:11435")).unwrap();
    assert!(host.builtin());
    assert_eq!(host.runtime, LocalRuntime::Ollama);
    assert_eq!(host.url, "http://localhost:11435");
    assert!(!host.enabled);
    let reopened = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    assert_eq!(reopened.host(hosts::OLLAMA).unwrap(), host);
    assert!(hosts::delete_host(&reopened, hosts::OLLAMA).is_err());
}

#[test]
fn host_config_serializes_only_key_presence_and_endpoint_changes_clear_old_credentials() {
    use crate::local_models::hosts;
    let dir = Temp::new();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let input = LocalHostInput {
        id: None,
        name: "Studio".into(),
        runtime: LocalRuntime::Openai,
        url: "https://studio.local/v1".into(),
        enabled: true,
        api_key: Some("test-native-secret-123".into()),
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    assert!(serde_json::to_value(&input)
        .unwrap()
        .get("apiKey")
        .is_none());
    let host = hosts::save_host_fixture(&state, input).unwrap();
    let info = hosts::host_info(&state, &host);
    assert!(info.has_api_key);
    assert_eq!(host.key().as_deref(), Some("test-native-secret-123"));
    let config = std::fs::read_to_string(dir.0.join("local-models-config.json")).unwrap();
    assert!(!config.contains("test-native-secret-123"));
    let changed = hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: Some(host.id.clone()),
            name: host.name.clone(),
            runtime: host.runtime,
            url: "https://different.local/v1".into(),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    assert!(!changed.has_api_key);
    assert!(changed.key().is_none());
    assert!(state.key_for_host(&host).is_err());
}

#[test]
fn failed_host_retarget_keeps_previous_url_and_key_together() {
    use crate::local_models::hosts;
    let dir = Temp::new();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let input = LocalHostInput {
        id: None,
        name: "Studio".into(),
        runtime: LocalRuntime::Openai,
        url: "https://old.example/v1".into(),
        enabled: true,
        api_key: Some("old-credential".into()),
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let original = hosts::save_host_fixture(&state, input.clone()).unwrap();
    let path = dir.0.join("local-models-config.json");
    let backup = dir.0.join("original.json");
    std::fs::rename(&path, &backup).unwrap();
    std::fs::create_dir(&path).unwrap();
    let update = LocalHostInput {
        id: Some(original.id.clone()),
        url: "https://replacement.example/v1".into(),
        api_key: Some("new-credential".into()),
        ..input
    };
    assert!(hosts::save_host_fixture(&state, update.clone()).is_err());
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&backup, &path).unwrap();
    let reloaded = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let old = reloaded.host(&original.id).unwrap();
    assert_eq!(old.url, "https://old.example/v1");
    assert_eq!(old.key().as_deref(), Some("old-credential"));
    let new = hosts::save_host_fixture(&state, update).unwrap();
    assert_eq!(new.url, "https://replacement.example/v1");
    assert_eq!(new.key().as_deref(), Some("new-credential"));
    assert!(old.key().is_none());
    assert!(state.key_for_host(&old).is_err());
}

#[test]
fn stale_probe_cannot_resurrect_a_removed_model() {
    use crate::local_models::{hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let host = state.host(hosts::OLLAMA).unwrap();
    let model = &curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap()
        .model;
    state
        .note_installed(
            &crate::local_models::HostRevision::new(host.clone(), &state.config_snapshot_for_test()),
            model,
        )
        .unwrap();
    let epoch = state.probe_epoch(&host).unwrap();
    let probe = hosts::Probe {
        result: LocalHostTestResult {
            ok: true,
            ..Default::default()
        },
        models: vec![hosts::Discovered::new(model.runtime_model_id.clone())],
        ..Default::default()
    };
    state
        .note_removed(
            &crate::local_models::HostRevision::new(host.clone(), &state.config_snapshot_for_test()),
            model,
        )
        .unwrap();
    assert!(!state.record_probe(&host, epoch, probe.clone()).unwrap());
    assert!(state
        .discovered_model(&host, &model.runtime_model_id)
        .is_none());
    assert!(state
        .record_probe(&host, state.probe_epoch(&host).unwrap(), probe)
        .unwrap());
    assert!(state
        .discovered_model(&host, &model.runtime_model_id)
        .is_some());
}

#[test]
fn endpoint_errors_redact_credentials_before_clipping() {
    use crate::local_models::hosts::redact_error;
    let text = format!(
        "{}{} Bearer opaque-token https://user:password@models.local/?api_key=query-secret",
        "x".repeat(291),
        "native-secret"
    );
    let redacted = redact_error(&text, Some("native-secret"));
    for secret in [
        "native-secret",
        "opaque-token",
        "user:password",
        "query-secret",
    ] {
        assert!(!redacted.contains(secret), "{redacted}");
    }
    assert!(!redacted[..300].contains("native"));
}

#[tokio::test]
async fn provider_model_reads_never_contact_a_configured_endpoint() {
    let dir = Temp::new();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = crate::local_models::hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: None,
            name: "cache only".into(),
            runtime: LocalRuntime::Ollama,
            url: format!("http://{}", listener.local_addr().unwrap()),
            enabled: true,
            api_key: Some("unused-native-key".into()),
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    let model = state
        .model(&model_key(&host.id, "qwen3-coder:30b"), None)
        .unwrap();
    state
        .note_installed(
            &crate::local_models::HostRevision::new(host.clone(), &state.config_snapshot_for_test()),
            &model,
        )
        .unwrap();
    for picker in [true, false] {
        let listed = if picker {
            crate::providers::list_models("local", Some(&state)).await
        } else {
            crate::providers::list_model_catalog("local", Some(&state)).await
        }
        .unwrap();
        assert!(listed.iter().any(|entry| entry.id == model.id));
    }
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
}

#[test]
fn settings_discovery_only_includes_lan_after_explicit_refresh() {
    for (scope, on_open, on_refresh) in [
        (EndpointScope::Loopback, true, true),
        (EndpointScope::Lan, false, true),
        (EndpointScope::External, false, false),
    ] {
        assert_eq!(crate::local_models::discovery_scope(scope, false), on_open);
        assert_eq!(crate::local_models::discovery_scope(scope, true), on_refresh);
    }
}

#[test]
fn older_probe_in_same_epoch_cannot_replace_a_newer_result() {
    use crate::local_models::{hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let host = state.host(hosts::OLLAMA).unwrap();
    let epoch = state.probe_epoch(&host).unwrap();
    let probe = |started, ok, name: &str| hosts::Probe {
        inventory_probe_started_at_ms: started,
        last_checked_at_ms: Some(started + 1),
        result: LocalHostTestResult {
            ok,
            latency_ms: Some(started),
            ..Default::default()
        },
        models: vec![hosts::Discovered::new(name.into())],
        ..Default::default()
    };
    assert!(state
        .record_probe(&host, epoch, probe(2, true, "new"))
        .unwrap());
    assert!(!state
        .record_probe(&host, epoch, probe(1, false, "old"))
        .unwrap());
    assert!(!state
        .record_probe(&host, epoch, probe(1, true, "old"))
        .unwrap());
    let info = hosts::host_info(&state, &host);
    assert!(info.reachable);
    assert_eq!(info.latency_ms, Some(2));
    assert_eq!(info.last_checked_at_ms, Some(3));
    assert!(state.discovered_model(&host, "new").is_some());
    assert!(state.discovered_model(&host, "old").is_none());
}

#[tokio::test]
async fn openai_and_unmanaged_mlx_cancel_when_the_host_changes_between_tool_rounds() {
    use crate::providers::Sink;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };
    for runtime in [LocalRuntime::Openai, LocalRuntime::Mlx] {
        for disable in [false, true] {
            let (dir, state, listener, host) = runner_fixture(runtime, Some(8192)).await;
            let config = run_config(&dir, model_key(&host.id, "fixture"));
            let (_keep_open, input) = tokio::sync::mpsc::unbounded_channel();
            let sink: Sink = Arc::new({
                let state = state.clone();
                let rounds = AtomicUsize::new(0);
                move |event| {
                    if event.text == "Running local inference"
                        && rounds.fetch_add(1, Ordering::SeqCst) == 1
                    {
                        mutate_turn_host(&state, &host, disable);
                    }
                }
            });
            let server = async {
                let (mut socket, path, _) = mock_request(&listener).await;
                assert_eq!(path, "/v1/chat/completions");
                mock_reply(&mut socket, "200 OK", concat!(
                    "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"list\",\"function\":{\"name\":\"list_dir\",\"arguments\":\"{\\\"path\\\":\\\".\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                    "data: [DONE]\n\n"
                )).await;
                assert!(
                    tokio::time::timeout(Duration::from_millis(150), listener.accept())
                        .await
                        .is_err()
                );
            };
            let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    crate::local_models::runner::run(config, sink, input, vec![], state, None),
                    server
                )
            })
            .await
            .unwrap();
            assert!(outcome
                .unwrap_err()
                .contains("Host settings changed or host was disabled"));
        }
    }
}

#[tokio::test]
async fn ollama_cancels_after_approval_if_the_host_is_disabled_or_retargeted() {
    use crate::providers::{RunInput, Sink};
    use std::{sync::Arc, time::Duration};
    for disable in [false, true] {
        let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, Some(8192)).await;
        let config = run_config(&dir, model_key(&host.id, "fixture"));
        let (send, input) = tokio::sync::mpsc::unbounded_channel();
        let sink: Sink = Arc::new({
            let state = state.clone();
            move |event| {
                if event.kind == "approval" {
                    mutate_turn_host(&state, &host, disable);
                    send.send(RunInput::Approval {
                        request_id: event.request_id.unwrap(),
                        approved: true,
                    })
                    .unwrap();
                }
            }
        });
        let server = async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/show");
            mock_reply(
                &mut socket,
                "200 OK",
                r#"{"remote_host":"https://ollama.com"}"#,
            )
            .await;
            assert!(
                tokio::time::timeout(Duration::from_millis(150), listener.accept())
                    .await
                    .is_err()
            );
        };
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                crate::local_models::runner::run(config, sink, input, vec![], state, None),
                server
            )
        })
        .await
        .unwrap();
        assert!(outcome
            .unwrap_err()
            .contains("Host settings changed or host was disabled"));
    }
}

#[tokio::test]
async fn ollama_discovery_drains_show_failures_and_surfaces_ps_independently() {
    use crate::local_models::hosts;
    use std::time::Duration;

    for (tags_ok, tags_stall) in [(true, false), (false, false), (false, true)] {
        let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
        let epoch = state.probe_epoch(&host).unwrap();
        let serve = async {
            let mut good_show = None;
            let mut stalled_tags = None;
            for _ in 0..if tags_ok { 5 } else { 3 } {
                let (mut socket, path, body) = mock_request(&listener).await;
                if path == "/api/show"
                    && serde_json::from_slice::<serde_json::Value>(&body).unwrap()["model"]
                        == "good"
                {
                    good_show = Some(socket);
                    continue;
                }
                if path == "/api/tags" && tags_stall {
                    stalled_tags = Some(socket);
                    continue;
                }
                let (status, body) = match path.as_str() {
                    "/api/version" => ("200 OK", r#"{"version":"fixture"}"#),
                    "/api/tags" if tags_ok => {
                        ("200 OK", r#"{"models":[{"model":"bad"},{"model":"good"}]}"#)
                    }
                    "/api/tags" | "/api/ps" | "/api/show" => ("500 Internal Server Error", "{}"),
                    _ => panic!("unexpected request {path}"),
                };
                mock_reply(&mut socket, status, body).await;
            }
            if let Some(mut socket) = stalled_tags {
                use tokio::io::AsyncReadExt;
                // Hold inventory open until the probe times out and closes its request.
                assert_eq!(socket.read(&mut [0]).await.unwrap(), 0);
            }
            if let Some(mut socket) = good_show {
                tokio::time::sleep(Duration::from_millis(40)).await;
                mock_reply(&mut socket, "200 OK", r#"{"capabilities":["tools"]}"#).await;
            }
        };
        let (probe, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(hosts::probe_host(&host, None), serve)
        })
        .await
        .unwrap();
        assert_eq!(probe.result.ok, tags_ok);
        assert!(probe.residency_stale);
        state.record_probe(&host, epoch, probe).unwrap();
        assert!(state.residency_refresh_note().unwrap().contains("/api/ps"));
        if tags_ok {
            assert_eq!(
                state.discovered_model(&host, "good").unwrap().tools,
                Some(true)
            );
        }
    }
}

#[tokio::test]
async fn deleting_a_host_cancels_an_active_turn_with_a_stalled_response() {
    use crate::providers::Sink;
    use std::{sync::Arc, time::Duration};

    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Openai, Some(8192)).await;
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let (_keep_open, input) = tokio::sync::mpsc::unbounded_channel();
    let server = async {
        let (_socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/v1/chat/completions");
        crate::local_models::hosts::delete_host(&state, &host.id).unwrap();
        // Leave the socket open and silent; only the host cancellation can end the turn.
        std::future::pending::<()>().await;
    };
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::select! {
            result = crate::local_models::runner::run(config, Arc::new(|_| {}) as Sink, input, vec![], state.clone(), None) => result,
            _ = server => unreachable!(),
        }
    }).await.unwrap();
    assert!(result
        .unwrap_err()
        .contains("Host settings changed or host was disabled"));
    assert!(crate::local_models::lock(&state.active_turns).is_empty());
}

#[tokio::test]
async fn disabling_ollama_host_cancels_in_flight_discovery() {
    use tokio::io::AsyncReadExt;

    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let epoch = state.probe_epoch(&host).unwrap().0;
    let serve = async {
        let (mut socket, path, _) = mock_request(&listener).await;
        assert!(matches!(path.as_str(), "/api/version" | "/api/tags" | "/api/ps"));
        mutate_turn_host(&state, &host, true);
        assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(state.discovery_probe(&host, epoch), serve)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(error) if error.contains("disabled")));
    assert!(state.probe_epoch(&host).is_none());
}

#[tokio::test]
async fn changing_host_cancels_in_flight_ollama_delete_with_an_uncertain_outcome() {
    use crate::local_models::{hosts, installer, selected_model};
    use tokio::io::AsyncReadExt;
    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let (model, revision) =
        selected_model(&state, &model_key(&host.id, "fixture"), None, None).unwrap();
    let serve = async {
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/delete");
        hosts::save_host_fixture(
            &state,
            LocalHostInput {
                id: Some(host.id.clone()),
                name: host.name.clone(),
                runtime: LocalRuntime::Ollama,
                url: host.url.clone(),
                enabled: false,
                api_key: None,
                clear_api_key: None,
                allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
            },
        )
        .unwrap();
        assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(installer::remove(&state, &model, &revision, Some(revision.epoch), || {}), serve)
    })
    .await
    .unwrap();
    assert_eq!(
        result.unwrap_err(),
        "Ollama removal outcome is uncertain; check the inventory on the previous server."
    );
}

#[tokio::test]
async fn host_revocation_waits_for_tool_admission_and_blocks_further_dispatch() {
    use crate::local_models::{hosts, HostRevision};
    let (_dir, state, _, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let revision = HostRevision::new(host.clone(), &crate::local_models::lock(&state.config));
    let request = state.register_host_request(&revision).unwrap();
    let (attempted, started) = std::sync::mpsc::channel();
    let (finished, revoked) = std::sync::mpsc::channel();
    let writer = state.clone();
    let revise = |host: hosts::Host| LocalHostInput {
        id: Some(host.id),
        name: host.name,
        runtime: LocalRuntime::Ollama,
        url: host.url,
        enabled: false,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let mut dispatches = 0;
    let mut revoker = None;
    request
        .admitted(async {
            dispatches += 1;
            revoker = Some(std::thread::spawn(move || {
                attempted.send(()).unwrap();
                hosts::save_host_fixture(&writer, revise(host)).unwrap();
                finished.send(()).unwrap();
            }));
            started.recv().unwrap();
            assert!(revoked
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_err());
            assert!(!request.cancel.is_cancelled());
            Ok(())
        })
        .await
        .unwrap();
    revoked
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    revoker.unwrap().join().unwrap();
    assert!(request.cancel.is_cancelled());
    assert!(request
        .admitted(async {
            dispatches += 1;
            Ok(())
        })
        .await
        .is_err());
    assert_eq!(dispatches, 1);
}

#[tokio::test]
async fn retargeting_a_resolved_host_aborts_ollama_delete_before_the_request() {
    use crate::local_models::{hosts, installer, selected_model};
    let (_dir, state, old_listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let replacement = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let key = model_key(&host.id, "qwen3-coder:30b");
    let (model, revision) =
        selected_model(&state, &key, None, None).unwrap();
    hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: Some(host.id.clone()),
            name: host.name,
            runtime: LocalRuntime::Ollama,
            url: format!("http://{}", replacement.local_addr().unwrap()),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    assert!(installer::remove(&state, &model, &revision, Some(revision.epoch), || {})
        .await
        .unwrap_err()
        .contains("Host settings changed"));
    let (replacement_model, replacement_revision) =
        selected_model(&state, &key, None, None).unwrap();
    assert_ne!(revision.epoch, replacement_revision.epoch);
    for confirmed in [None, Some(revision.epoch)] {
        assert!(installer::remove(&state, &replacement_model, &replacement_revision, confirmed, || {})
            .await.unwrap_err().contains("Confirm removal for the current model host settings"));
    }
    for listener in [old_listener, replacement] {
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn revoking_saved_host_cancels_replacement_key_and_clear_key_tests() {
    use crate::local_models::hosts;
    use tokio::io::AsyncReadExt;

    for clear in [false, true] {
        let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Openai, None).await;
        let input = LocalHostInput {
            id: Some(host.id.clone()),
            name: host.name.clone(),
            runtime: host.runtime,
            url: host.url.clone(),
            enabled: true,
            api_key: (!clear).then(|| "replacement-fixture-token".into()),
            clear_api_key: Some(clear),
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        };
        let serve = async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/v1/models");
            if clear {
                mutate_turn_host(&state, &host, true);
            } else {
                hosts::delete_host(&state, &host.id).unwrap();
            }
            assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(hosts::test_host(&state, Some(host.id.clone()), None, Some(input)), serve)
        }).await.unwrap();
        assert!(result.unwrap_err().contains("host was disabled"));
        assert!(crate::local_models::lock(&state.draft_probe).is_none());
    }
}

#[tokio::test]
async fn ollama_local_dispatch_requires_consent_and_host_edits_invalidate_it() {
    use crate::providers::{self, RunInput, Sink};
    use std::sync::Arc;
    use crate::local_models::{hosts, runner, HostRevision};

    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    crate::local_models::lock(&state.ollama_inference_consent).remove(&host.id);
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let show = || async {
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/show");
        mock_reply(&mut socket, "200 OK", r#"{"model_info":{"general.architecture":"qwen3"}}"#).await;
    };

    let (_keep, input) = tokio::sync::mpsc::unbounded_channel();
    providers::mark_worker_run(&config.session_id, &config.session_id, true);
    let (refusal, ()) = tokio::join!(runner::run(config.clone(),
        Arc::new(|event| assert_ne!(event.kind, "approval")), input, vec![], state.clone(), None), show());
    providers::clear_worker_run(&config.session_id, &config.session_id);
    assert!(refusal.unwrap_err().contains("cannot enforce local-only dispatch server-side without prior user consent"));

    let (answer, input) = tokio::sync::mpsc::unbounded_channel();
    let sink: Sink = Arc::new(move |event| {
        if event.kind == "approval" {
            assert!(event.text.contains("Mutable model tags could be routed externally"));
            answer.send(RunInput::Approval {
                request_id: event.request_id.unwrap(),
                approved: true,
            }).unwrap();
        }
    });
    let serve = async {
        show().await;
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/chat");
        mock_reply(&mut socket, "200 OK", r#"{"message":{"content":"done"},"done":true}"#).await;
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
        tokio::join!(runner::run(config, sink, input, vec![], state.clone(), None), serve)
    }).await.unwrap();
    result.unwrap();
    let revision = HostRevision::new(host.clone(), &state.config_snapshot_for_test());
    assert!(state.ollama_inference_consented(&host.id, revision.epoch));

    let renamed = hosts::save_host_fixture(&state, LocalHostInput {
        id: Some(host.id.clone()),
        name: "Renamed endpoint".into(),
        runtime: host.runtime,
        url: host.url.clone(),
        enabled: true,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    assert!(!hosts::host_info(&state, &renamed).ollama_dispatch_consented);
    assert!(!state.ollama_inference_consented(&host.id, revision.epoch));
    assert!(state.grant_ollama_inference_consent(&revision).is_err());
}
