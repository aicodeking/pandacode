use super::*;

#[tokio::test]
async fn mlx_partial_requires_hash_and_checks_complete_staging() {
    use crate::local_models::installer::{resumable_offset, verify_hash};
    let dir = Temp::new();
    let part = dir.0.join("config.json.part");
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    std::fs::write(&part, "a").unwrap();
    assert_eq!(resumable_offset(&part, 3, None).await.unwrap(), 0);
    assert_eq!(resumable_offset(&part, 3, Some(expected)).await.unwrap(), 1);
    std::fs::write(&part, "bad").unwrap();
    assert_eq!(resumable_offset(&part, 3, Some(expected)).await.unwrap(), 0);
    assert!(!verify_hash(&part, expected).await.unwrap());
    std::fs::write(&part, "abc").unwrap();
    assert_eq!(resumable_offset(&part, 3, Some(expected)).await.unwrap(), 3);
}

#[test]
fn disabling_and_deleting_host_cancel_downloads_by_host_and_job_id() {
    use crate::local_models::{hosts, installer, Cancellation, LocalModelsState};
    let dir = Temp::new();
    let state = std::sync::Arc::new(LocalModelsState::new(dir.0.clone()).unwrap());
    let input = |id, enabled| LocalHostInput {
        id,
        name: "host".into(),
        runtime: LocalRuntime::Ollama,
        url: "http://127.0.0.1:11434".into(),
        enabled,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let host = hosts::save_host_fixture(&state, input(None, true)).unwrap();
    let job = |id: &str| {
        let cancel = std::sync::Arc::new(Cancellation::default());
        crate::local_models::lock(&state.downloads).insert(
            id.into(),
            installer::Download {
                cancel: cancel.clone(),
                progress: LocalModelDownloadProgress {
                    model_id: id.into(),
                    host_id: host.id.clone(),
                    runtime: LocalCatalogRuntime::Ollama,
                    phase: DownloadPhase::Resolving,
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: None,
                    speed_bytes_per_sec: None,
                    status_text: String::new(),
                    error: None,
                },
            },
        );
        cancel
    };
    let disabled = job("not-in-catalog-a");
    hosts::save_host_fixture(&state, input(Some(host.id.clone()), false)).unwrap();
    assert!(disabled.is_cancelled());
    let removed = job("not-in-catalog-b");
    hosts::delete_host(&state, &host.id).unwrap();
    assert!(removed.is_cancelled());
    let direct = job("not-in-catalog-c");
    installer::cancel(&state, "not-in-catalog-c").unwrap();
    assert!(direct.is_cancelled());
}

#[tokio::test]
async fn unreachable_loopback_ollama_has_immediate_install_guidance() {
    use crate::local_models::{hosts, installer};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut host = hosts::builtins()
        .into_iter()
        .find(|host| host.id == hosts::OLLAMA)
        .unwrap();
    host.url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let connection = hosts::Connection::new(&host, None).await.unwrap();
    assert_eq!(
        installer::ensure_ollama_ready(&connection)
            .await
            .unwrap_err(),
        installer::OLLAMA_SETUP
    );
    assert!(crate::local_models::mlx_runtime::MLX_SETUP.contains("pip install mlx-lm"));
}

#[tokio::test]
async fn mlx_staging_cleanup_removes_abandoned_partial_files() {
    let dir = Temp::new();
    let models = dir.0.join("mlx-models");
    std::fs::create_dir(&models).unwrap();
    let stage = models.join("stage");
    for result in [None, Some(Err("aborted".to_owned()))] {
        std::fs::create_dir(&stage).unwrap();
        std::fs::write(stage.join("weights.part"), "partial").unwrap();
        assert_eq!(
            crate::local_models::installer::cleanup_mlx(&models, &stage, result.clone()).await,
            result
        );
        assert!(!stage.exists());
    }
}

#[tokio::test]
async fn curated_ollama_install_uses_the_explicit_host_and_lan_is_the_default_when_local_is_offline(
) {
    use crate::local_models::{hosts, install_selected, LocalCatalogRuntime, LocalModelsState};
    let dir = Temp::new();
    let state = std::sync::Arc::new(LocalModelsState::new(dir.0.clone()).unwrap());
    let lan_address = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| std::net::SocketAddr::new(interface.ip(), 11434))
        .find(|address| {
            validate_endpoint_url(&format!("http://{address}"))
                .is_ok_and(|endpoint| endpoint.scope == EndpointScope::Lan)
        });
    let lan_listener = if let Some(mut address) = lan_address {
        address.set_port(0);
        tokio::net::TcpListener::bind(address).await.ok()
    } else {
        None
    };
    let loopback_fixture = lan_listener.is_none();
    let listener = match lan_listener {
        Some(listener) => listener,
        None => tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
    };
    let fixture_url = format!("http://{}", listener.local_addr().unwrap());
    let input = LocalHostInput {
        id: None,
        name: "Office Studio".into(),
        runtime: LocalRuntime::Ollama,
        url: if loopback_fixture {
            "http://192.168.1.25:11434".into()
        } else {
            fixture_url.clone()
        },
        enabled: true,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let lan = hosts::save_host_fixture(&state, input.clone()).unwrap();
    let mut probe = hosts::Probe::default();
    probe.result.ok = true;
    state
        .record_probe(&lan, state.probe_epoch(&lan).unwrap(), probe)
        .unwrap();
    let package = curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap();
    let id = &package.model.runtime_model_id;
    let models = crate::local_models::catalog::models(&state, &SystemHardware::default());
    let rows: Vec<_> = models
        .iter()
        .filter(|model| model.runtime == LocalRuntime::Ollama && &model.runtime_model_id == id)
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].host_id, lan.id);
    assert_eq!(rows[0].host_scope, EndpointScope::Lan);

    // On machines with no private interface, cover LAN catalog selection with
    // the recorded probe and send the pull to the same host ID over loopback.
    let endpoint = if loopback_fixture {
        hosts::save_host_fixture(
            &state,
            LocalHostInput {
                id: Some(lan.id),
                url: fixture_url,
                ..input
            },
        )
        .unwrap()
    } else {
        lan
    };
    let default_row_key = model_key(hosts::OLLAMA, id);
    let server = async {
        if loopback_fixture {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/version");
            mock_reply(&mut socket, "200 OK", "{}").await;
        }
        let (mut socket, path, body) = mock_request(&listener).await;
        assert_eq!(path, "/api/pull");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["model"],
            *id
        );
        mock_reply(&mut socket, "200 OK", "{\"status\":\"success\"}\n").await;
    };
    let install = install_selected(
        None,
        &state,
        &default_row_key,
        Some(&endpoint.id),
        Some(LocalRuntime::Ollama),
    );
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(install, server)
    })
    .await
    .unwrap();
    assert!(result.unwrap());
    assert!(state.discovered_model(&endpoint, id).is_some());
}

#[tokio::test]
async fn ollama_load_and_unload_require_fresh_local_execution_evidence() {
    use crate::local_models::{installer, selected_model};

    for load in [true, false] {
        for (status, show, expected) in [
            ("200 OK", r#"{"remote_host":"https://ollama.com"}"#, "Ollama Cloud"),
            ("200 OK", "{}", "Could not verify local Ollama execution"),
            ("503 Unavailable", "{}", "Could not verify local Ollama execution"),
        ] {
            let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
            let (model, revision) =
                selected_model(&state, &model_key(&host.id, "fixture"), None, None).unwrap();
            let serve = async {
                let (mut socket, path, _) = mock_request(&listener).await;
                assert_eq!(path, "/api/show");
                mock_reply(&mut socket, status, show).await;
            };
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                tokio::join!(installer::set_loaded(&state, &model, &revision, load, false, None), serve)
            })
            .await
            .unwrap();
            let error = result.unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept())
                .await
                .is_err());
        }
    }
}

#[tokio::test]
async fn ollama_load_and_unload_report_uncertain_outcomes_after_retarget_or_disconnect() {
    use crate::local_models::{installer, selected_model};
    use tokio::io::AsyncReadExt;

    for load in [true, false] {
        for retarget in [false, true] {
            let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
            let (model, revision) =
                selected_model(&state, &model_key(&host.id, "fixture"), None, None).unwrap();
            let epoch = state.probe_epoch(&host).unwrap();
            let serve = async {
                let (mut socket, path, _) = mock_request(&listener).await;
                assert_eq!(path, "/api/show");
                mock_reply(&mut socket, "200 OK", r#"{"model_info":{"general.architecture":"qwen3"}}"#).await;
                let (mut socket, path, body) = mock_request(&listener).await;
                assert_eq!(path, "/api/generate");
                let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(payload["keep_alive"], if load { serde_json::json!("10m") } else { serde_json::json!(0) });
                if retarget {
                    mutate_turn_host(&state, &host, false);
                    assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
                }
            };
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                tokio::join!(installer::set_loaded(&state, &model, &revision, load, false, None), serve)
            })
            .await
            .unwrap();
            let error = result.unwrap_err();
            assert!(error.contains("outcome is uncertain"), "{error}");
            assert_eq!(state.probe_epoch(&host), (!retarget).then_some(epoch));
        }
    }
}

#[tokio::test]
async fn revoked_ollama_pull_does_not_publish_a_completed_install() {
    use crate::local_models::{install_selected, lock};
    use tokio::io::AsyncReadExt;

    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let package = "qwen3-coder:30b";
    let id = model_key(&host.id, package);
    let serve = async {
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/version");
        mock_reply(&mut socket, "200 OK", "{}").await;
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/pull");
        mutate_turn_host(&state, &host, false);
        assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(install_selected(None, &state, &id, None, None), serve)
    }).await.unwrap();
    assert!(result.unwrap_err().contains("pull outcome is uncertain"));
    assert!(state.discovered_model(&host, package).is_none());
    assert_eq!(lock(&state.downloads)[&id].progress.phase, DownloadPhase::Error);
}

#[tokio::test]
async fn ollama_load_and_unload_need_confirmation_on_unconsented_hosts() {
    use crate::local_models::{hosts, installer, selected_model};

    for load in [false, true] {
        let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
        crate::local_models::lock(&state.ollama_lifecycle_consent).remove(&host.id);
        crate::local_models::lock(&state.ollama_inference_consent).remove(&host.id);
        let (model, revision) =
            selected_model(&state, &model_key(&host.id, "fixture"), None, None).unwrap();
        let show = || async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/show");
            mock_reply(&mut socket, "200 OK", r#"{"model_info":{"general.architecture":"qwen3"}}"#).await;
        };
        let (refusal, ()) = tokio::join!(installer::set_loaded(&state, &model, &revision, load, false, None), show());
        assert!(refusal.unwrap_err().contains("Explicit confirmation is required"));
        assert!(!hosts::host_info(&state, &host).ollama_dispatch_consented);

        for confirmed in [true, false] {
            let serve = async {
                show().await;
                for (expected, reply) in [
                    ("/api/generate", r#"{"done":true}"#),
                    ("/api/ps", r#"{"models":[]}"#),
                ] {
                    let (mut socket, path, _) = mock_request(&listener).await;
                    assert_eq!(path, expected);
                    mock_reply(&mut socket, "200 OK", reply).await;
                }
            };
            let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(4), async {
                tokio::join!(installer::set_loaded(&state, &model, &revision, load, confirmed, confirmed.then_some(revision.epoch)), serve)
            }).await.unwrap();
            result.unwrap();
            assert!(hosts::host_info(&state, &host).ollama_dispatch_consented);
        }
        let config = run_config(&dir, model_key(&host.id, "fixture"));
        let (answer, input) = tokio::sync::mpsc::unbounded_channel();
        let sink: crate::providers::Sink = std::sync::Arc::new(move |event| {
            if event.kind == "approval" {
                assert!(event.text.contains("cannot enforce local-only dispatch server-side"));
                answer.send(crate::providers::RunInput::Approval {
                    request_id: event.request_id.unwrap(),
                    approved: false,
                }).unwrap();
            }
        });
        let (inference, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(crate::local_models::runner::run(config, sink, input, vec![], state.clone(), None), show())
        }).await.unwrap();
        assert!(inference.unwrap_err().contains("dispatch consent was declined"));
    }
}

#[tokio::test]
async fn complete_hf_cache_is_listed_and_the_runner_asks_before_loading_it() {
    use crate::providers::{self, RunInput, Sink};
    use std::sync::Arc;
    use crate::local_models::{catalog, hosts, installer, LocalModelsState};

    let dir = Temp::new();
    let state = Arc::new(LocalModelsState::new(dir.0.join("app-data")).unwrap());
    let packages: Vec<_> = curated().iter()
        .filter(|entry| entry.runtime == LocalCatalogRuntime::Mlx).take(2).collect();
    let cached = &packages[0].model.runtime_model_id;
    let failed = &packages[1].model.runtime_model_id;
    let hub = dir.0.join("hf-hub");
    let prefix = cached.replace('/', "--");
    let snapshot = hub.join(format!("models--{prefix}/snapshots/{}", "1".repeat(40)));
    let complete = |path: &std::path::Path| {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("config.json"), "{}").unwrap();
        std::fs::write(path.join("model.safetensors"), "weight data").unwrap();
    };
    complete(&snapshot);
    std::fs::write(snapshot.join("tokenizer_config.json"), "{}").unwrap();
    assert!(installer::hf_mlx_snapshot(&state.dir, &hub, cached).is_none());
    assert!(!state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    assert!(!catalog::models(&state, &SystemHardware::default()).iter()
        .find(|model| model.runtime_model_id == *cached).unwrap().installed);

    std::fs::write(snapshot.join("tokenizer.json"), "{}").unwrap();
    complete(&installer::managed_path(&state.dir, failed).unwrap());
    assert!(state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    assert!(!state.mlx_inventory.refresh_from(&state.dir, Some(&hub)));
    let models = catalog::models(&state, &SystemHardware::default());
    let imported = models.iter().find(|model| model.runtime_model_id == *cached).unwrap();
    assert!(imported.installed);
    assert_eq!(serde_json::to_value(imported).unwrap()["verificationState"], "unverified_cache");
    let failed = models.iter().find(|model| model.runtime_model_id == *failed).unwrap();
    assert!(!failed.installed && failed.verification_state.is_none());

    let config = run_config(&dir, model_key(hosts::MLX, cached));
    let (answer, input) = tokio::sync::mpsc::unbounded_channel();
    let sink: Sink = Arc::new(move |event| {
        assert_ne!(event.kind, "turn_start");
        if event.kind == "approval" {
            assert!(event.text.contains("unverified Hugging Face cache"));
            answer.send(RunInput::Approval {
                request_id: event.request_id.unwrap(),
                approved: false,
            }).unwrap();
        }
    });
    let denied = tokio::time::timeout(std::time::Duration::from_secs(3),
        crate::local_models::runner::run(config.clone(), sink, input, vec![], state.clone(), None),
    ).await.unwrap().unwrap_err();
    assert!(denied.contains("Explicit approval is required"));

    let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
    providers::mark_worker_run(&config.session_id, &config.session_id, true);
    let result = crate::local_models::runner::run(config.clone(),
        Arc::new(|event| assert_ne!(event.kind, "approval")), input, vec![], state, None).await;
    providers::clear_worker_run(&config.session_id, &config.session_id);
    assert!(result.unwrap_err().contains("Explicit approval is required"));
}

#[tokio::test]
async fn ollama_pull_transport_failure_reconciles_inventory_without_claiming_success() {
    use crate::local_models::{installer, lock, selected_model};
    use std::cell::Cell;
    use tokio::io::AsyncWriteExt;
    use std::time::Duration;

    for send_headers in [false, true] {
        let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
        let package = "qwen3-coder:30b";
        let id = model_key(&host.id, package);
        let server = async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/version");
            mock_reply(&mut socket, "200 OK", "{}").await;
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/pull");
            if send_headers {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\n{\"status\":\"verifying\"}\n").await.unwrap();
            }
            drop(socket);
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/tags");
            mock_reply(&mut socket, "200 OK", &serde_json::json!({
                "models": [{"model": package, "size": 1024}]
            }).to_string()).await;
        };
        let (model, revision) = selected_model(&state, &id, None, None).unwrap();
        let notifications = Cell::new(0);
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(installer::install(None, &state, model, revision, || notifications.set(notifications.get() + 1)), server)
        }).await.unwrap();
        assert!(result.unwrap_err().contains("the host currently lists the model"));
        assert_eq!(notifications.get(), 1);
        assert!(state.discovered_model(&host, package).is_some());
        assert_eq!(lock(&state.downloads)[&id].progress.phase, DownloadPhase::Error);
    }
}

#[tokio::test]
async fn ollama_delete_reconciles_missing_models_after_404_or_disconnect() {
    use crate::local_models::{installer, selected_model};
    use tokio::io::AsyncWriteExt;
    for not_found in [false, true] {
        let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
        let key = model_key(&host.id, "fixture");
        let (model, revision) = selected_model(&state, &key, None, None).unwrap();
        assert!(model.installed);
        let published = std::cell::Cell::new(0);
        let serve = async {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/delete");
            if not_found {
                mock_reply(&mut socket, "404 Not Found", "{}").await;
            } else {
                socket.shutdown().await.unwrap();
            }
            drop(socket);
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/tags");
            mock_reply(&mut socket, "200 OK", r#"{"models":[]}"#).await;
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(installer::remove(&state, &model, &revision, Some(revision.epoch), || {
                published.set(published.get() + 1);
            }), serve)
        }).await.unwrap();
        result.unwrap();
        assert_eq!(published.get(), 1);
        assert!(state.discovered_model(&host, "fixture").is_none());
    }
}
