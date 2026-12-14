use super::*;

#[tokio::test]
async fn builtin_mlx_save_and_test_reject_endpoints_managed_start_cannot_use() {
    use crate::local_models::{hosts, LocalModelsState};
    let dir = Temp::new();
    let state = std::sync::Arc::new(LocalModelsState::new(dir.0.clone()).unwrap());
    for url in ["https://127.0.0.1:8765/v1", "http://[::1]:8765/v1"] {
        let input = LocalHostInput {
            id: Some(hosts::MLX.into()),
            name: "MLX".into(),
            runtime: LocalRuntime::Mlx,
            url: url.into(),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        };
        assert!(hosts::save_host_fixture(&state, input.clone()).unwrap_err().contains("Managed MLX needs"));
        assert!(hosts::test_host(&state, Some(hosts::MLX.into()), None, Some(input))
            .await.unwrap_err().contains("Managed MLX needs"));
    }
    let input = LocalHostInput {
        id: Some(hosts::MLX.into()),
        name: "MLX".into(),
        runtime: LocalRuntime::Mlx,
        url: "http://localhost:8765/v1".into(),
        enabled: false,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    assert!(!hosts::save_host_fixture(&state, input).unwrap().enabled);
}

#[tokio::test]
async fn retargeted_host_test_uses_origin_revocation_and_never_reuses_its_key() {
    use crate::local_models::{hosts, lock};
    use tokio::io::AsyncReadExt;
    use std::time::Duration;

    for supplied_key in [None, Some("replacement-fixture-token")] {
        let (_dir, state, _original, host) = runner_fixture(LocalRuntime::Openai, None).await;
        let host = hosts::save_host_fixture(&state, LocalHostInput {
            id: Some(host.id.clone()),
            name: host.name.clone(),
            runtime: host.runtime,
            url: host.url.clone(),
            enabled: true,
            api_key: Some("saved-fixture-token".into()),
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        }).unwrap();
        assert_eq!(state.key_for_host(&host).unwrap().as_deref(), Some("saved-fixture-token"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let input = LocalHostInput {
            id: None,
            name: "Edited endpoint".into(),
            runtime: host.runtime,
            url: format!("http://{}", listener.local_addr().unwrap()),
            enabled: true,
            api_key: supplied_key.map(str::to_owned),
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        };
        let serve = async {
            let (mut socket, path, _, authorization) = mock_request_with_authorization(&listener).await;
            assert_eq!(path, "/v1/models");
            assert_eq!(authorization, supplied_key.map(|key| format!("Bearer {key}")));
            hosts::delete_host(&state, &host.id).unwrap();
            assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(hosts::test_host(&state, supplied_key.is_none().then(|| host.id.clone()),
                Some(host.id.clone()), Some(input)), serve)
        }).await.unwrap();
        assert!(result.unwrap_err().contains("host was disabled"));
        assert!(lock(&state.draft_probe).is_none());
    }
}

#[tokio::test]
async fn retargeted_openai_host_needs_history_approval_and_remembers_it_across_restart() {
    use crate::providers::{self, RunInput, Sink};
    use serde_json::{json, Value};
    use std::{sync::Arc, time::Duration};
    use crate::local_models::{hosts, runner, LocalModelsState};

    let (dir, state, original, host) = runner_fixture(LocalRuntime::Openai, None).await;
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let chat = |listener| async move {
        let (mut socket, endpoint, body) = mock_request(listener).await;
        assert_eq!(endpoint, "/v1/chat/completions");
        let body: Value = serde_json::from_slice(&body).unwrap();
        mock_reply(&mut socket, "200 OK", concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        )).await;
        body
    };
    let no_approval: Sink = Arc::new(|event| assert_ne!(event.kind, "approval"));
    let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
    let (initial, _) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(runner::run(config.clone(), no_approval.clone(), input, vec![], state.clone(), None), chat(&original))
    }).await.unwrap();
    initial.unwrap();

    let replacement = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let new_url = format!("http://{}", replacement.local_addr().unwrap());
    let changed = hosts::save_host_fixture(&state, LocalHostInput {
        id: Some(host.id.clone()), name: host.name.clone(), runtime: host.runtime,
        url: new_url.clone(), enabled: true, api_key: None, clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    state.remember_discovered(&changed, state.probe_epoch(&changed).unwrap(), hosts::Discovered::new("fixture".into())).unwrap();
    let history = vec![json!({"role": "assistant", "content": "private prior response", "createdAt": 1})];

    // Both a bound conversation and an older conversation without a saved binding need consent.
    let legacy = run_config(&dir, config.model.clone());
    for turn in [&config, &legacy] {
        let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
        providers::mark_worker_run(&turn.session_id, &turn.session_id, true);
        let error = runner::run(turn.clone(), no_approval.clone(), input, history.clone(), state.clone(), None).await.unwrap_err();
        providers::clear_worker_run(&turn.session_id, &turn.session_id);
        assert!(error.contains("Explicit approval is required"));
    }
    assert!(tokio::time::timeout(Duration::from_millis(30), replacement.accept()).await.is_err());

    let (answer, input) = tokio::sync::mpsc::unbounded_channel();
    let sink: Sink = Arc::new(move |event| {
        if event.kind == "approval" {
            assert!(event.text.contains(&new_url));
            assert!(event.text.contains("conversation history"));
            answer.send(RunInput::Approval {
                request_id: event.request_id.unwrap(), approved: true,
            }).unwrap();
        }
    });
    let (approved, request) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(runner::run(config.clone(), sink, input, history.clone(), state.clone(), None), chat(&replacement))
    }).await.unwrap();
    approved.unwrap();
    let prior = &request["messages"][1];
    assert_eq!(prior["content"], "private prior response");
    assert!(prior.get("createdAt").is_none());

    let restored = Arc::new(LocalModelsState::new(state.dir.clone()).unwrap());
    let (_hold, input) = tokio::sync::mpsc::unbounded_channel();
    let (continued, _) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(runner::run(config, no_approval, input, history, restored, None), chat(&replacement))
    }).await.unwrap();
    continued.unwrap();
}
