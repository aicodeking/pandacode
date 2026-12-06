use super::*;

#[test]
fn first_token_delay_resets_and_tracks_the_current_round() {
    let temp = Temp::new();
    let state = LocalModelsState::new(temp.0.clone()).unwrap();
    let model = &crate::local_models::catalog::curated()[0].model;
    let mut meter = Meter::new(&state, "round-ttft", model, false, 0);
    for delay in [0, 175, 40] {
        meter.start_round(&[], &[]);
        assert_eq!(state.displayed_telemetry().ttft_ms, None);
        meter.observe(4, meter.round_started + Duration::from_millis(delay));
        assert_eq!(state.displayed_telemetry().ttft_ms, Some(delay));
    }
}

#[tokio::test]
async fn mlx_lease_is_available_during_a_tool_approval() {
    let temp = Temp::new();
    let state = Arc::new(LocalModelsState::new(temp.0.join("app")).unwrap());
    let model_host = state.host(hosts::MLX).unwrap();
    let revision = HostRevision::new(model_host.clone(), &lock(&state.config));
    let config = run_config(&temp, "unused".into());
    let conn = hosts::Connection::new(&model_host, None).await.unwrap();
    let host = ToolHost {
        tools: vec![json!({"name":"fixture_review"})],
        approval_tools: ["fixture_review".into()].into_iter().collect(),
        handler: Arc::new(|_, _| Box::pin(async { Ok(json!({"done":true})) })),
    };
    let (request, mut pending) = mpsc::unbounded_channel();
    let sink: Sink = Arc::new(move |event| {
        if event.kind == "approval" {
            request.send(event.request_id.unwrap()).unwrap();
        }
    });
    let turn = Turn { admission: None, config: &config, state: &state, sink: &sink, host: Some(&host) };
    let (approve, mut approvals) = mpsc::channel(1);
    let call = Call { name: "fixture_review".into(), arguments: "{}".into(), ..Default::default() };
    let round = async {
        let round_lease = turn.mlx_round_lease().await;
        assert!(state.mlx.exclusive.try_lock().is_err());
        drop(round_lease);
        turn.tool(&revision, &temp.0, &call, &mut approvals, &conn, 1000).await
    };
    let user = async {
        let id = pending.recv().await.unwrap();
        let settings_lease = state.mlx.exclusive.try_lock().expect("tool approval must not hold the MLX lease");
        drop(settings_lease);
        approve.send((id, true)).await.unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(round, user) }).await.unwrap();
    assert!(result.unwrap().contains("done"));
}

#[tokio::test(start_paused = true)]
async fn mlx_prefill_progress_extends_idle_deadline_but_not_the_turn_and_publishes_rate() {
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    state.monitor.change(&state.dir, LocalMonitorPreferencesPatch {
        enabled: Some(true), ..Default::default()
    }).unwrap();
    let model = &crate::local_models::catalog::curated().iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx).unwrap().model;
    let mut meter = Meter::new(&state, "prefill", model, true, 0);
    meter.start_round(&[], &[]);
    let mut parser = Parser::new(Wire::Openai);
    let turn = DeadlineInstant::now() + Duration::from_secs(240);
    let mut deadline = StreamDeadline::new(turn, 0);
    let mut sample = |line| {
        if let Some(Frame::Prefill(tokens)) = parser.line(line).unwrap() {
            meter.prefill(tokens, &mut deadline);
        }
        deadline.check()
    };
    tokio::time::advance(Duration::from_secs(80)).await;
    assert!(sample(": keepalive 800/2000").is_ok());
    tokio::time::advance(Duration::from_secs(80)).await;
    assert!(sample(r#": {"type":"prompt_progress","processed":1600,"total":2000}"#).is_ok());
    let telemetry = state.displayed_telemetry();
    assert_eq!(telemetry.status, LocalMonitorStatus::Prefilling);
    assert_eq!(telemetry.prompt_tokens, 1600);
    assert_eq!(telemetry.prompt_tokens_per_sec, Some(10.0));
    tokio::time::advance(Duration::from_secs(80)).await;
    assert!(sample(": prompt progress: 2000 / 2000").unwrap_err().contains("15-minute"));
}

#[test]
fn reported_context_marks_tool_definition_estimates_until_server_usage() {
    let temp = Temp::new();
    let state = LocalModelsState::new(temp.0.clone()).unwrap();
    let model = &crate::local_models::catalog::curated()[0].model;
    let mut meter = Meter::new(&state, "tool-estimate", model, false, 0);
    let messages = [json!({"role":"user","content":"Hello"})];
    meter.start_round(&messages, &[]);
    let baseline = meter.telemetry.context_used_tokens;
    let definitions = [json!({"function":{"name":"fixture","description":"x".repeat(2000)}})];
    meter.start_round(&messages, &definitions);
    assert!(meter.telemetry.context_used_tokens > baseline + 500);
    assert_eq!(serde_json::to_value(&meter.telemetry).unwrap()["contextTokensEstimated"], true);
    meter.usage(Wire::Ollama, &json!({"prompt_eval_count":80,"eval_count":20}));
    meter.finish_round();
    assert_eq!(meter.telemetry.context_used_tokens, 100);
    assert!(!meter.telemetry.context_tokens_estimated);
}

#[test]
fn monitor_waits_for_both_usage_counts_and_disables_cloud_unload() {
    let temp = Temp::new();
    let state = LocalModelsState::new(temp.0.clone()).unwrap();
    let mut model = crate::local_models::catalog::curated().iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama).unwrap().model.clone();
    model.host_scope = EndpointScope::External;
    let mut meter = Meter::new(&state, "cloud-fixture", &model, false, 0);
    assert!(!meter.telemetry.can_unload);
    for (first, second) in [
        (json!({"prompt_eval_count":60}), json!({"eval_count":20})),
        (json!({"eval_count":20}), json!({"prompt_eval_count":60})),
    ] {
        meter.start_round(&[], &[]);
        assert!(meter.telemetry.context_tokens_estimated);
        meter.usage(Wire::Ollama, &first);
        assert!(meter.telemetry.context_tokens_estimated);
        meter.usage(Wire::Ollama, &second);
        assert!(!meter.telemetry.context_tokens_estimated);
        assert_eq!(meter.telemetry.context_used_tokens, 80);
    }
}

#[tokio::test(start_paused = true)]
async fn mlx_suffix_prefill_reports_rate_without_shrinking_context() {
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let model = &crate::local_models::catalog::curated().iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx).unwrap().model;
    let mut meter = Meter::new(&state, "suffix", model, true, 0);
    meter.start_round(&[json!({"role": "user", "content": "x".repeat(1024)})], &[]);
    let estimated = meter.telemetry.context_used_tokens;
    let mut deadline = StreamDeadline::new(DeadlineInstant::now() + TURN_LIMIT, 0);
    tokio::time::advance(Duration::from_secs(2)).await;
    meter.prefill(64, &mut deadline);
    assert_eq!(meter.telemetry.prompt_tokens_per_sec, Some(32.0));
    assert_eq!(meter.telemetry.context_used_tokens, estimated);
    meter.observe(4, Instant::now());
    assert!(meter.telemetry.context_used_tokens > estimated);
    meter.usage(Wire::Openai, &json!({"usage":{"prompt_tokens":100,"completion_tokens":1}}));
    meter.finish_round();
    assert_eq!(meter.telemetry.context_used_tokens, 101);
}

#[tokio::test(start_paused = true)]
async fn mlx_duplicate_or_regressing_prefill_progress_cannot_keep_a_stalled_stream_alive() {
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    state.monitor.change(&state.dir, LocalMonitorPreferencesPatch {
        enabled: Some(true), ..Default::default()
    }).unwrap();
    let model = &crate::local_models::catalog::curated().iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx).unwrap().model;
    let mut meter = Meter::new(&state, "prefill", model, true, 0);
    meter.start_round(&[], &[]);
    let mut parser = Parser::new(Wire::Openai);
    let mut deadline = StreamDeadline::new(DeadlineInstant::now() + TURN_LIMIT, 0);
    tokio::time::advance(RATE_INTERVAL).await;
    if let Some(Frame::Prefill(tokens)) = parser.line(": keepalive 512/1000").unwrap() {
        meter.prefill(tokens, &mut deadline);
    }
    tokio::time::advance(NO_PROGRESS - Duration::from_secs(1)).await;
    for line in [": keepalive 512/1000", ": keepalive 511/1000", ": keepalive 1001/1000", ": keepalive"] {
        if let Some(Frame::Prefill(tokens)) = parser.line(line).unwrap() {
            meter.prefill(tokens, &mut deadline);
        }
    }
    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(deadline.check().unwrap_err(), NO_PROGRESS_MESSAGE);
    assert_eq!(state.displayed_telemetry().prompt_tokens, 512);
}

#[test]
fn small_context_team_note_pages_preserve_offsets() {
    let objective = "Read every \"quoted\" criterion. 🧪\n\n".repeat(80);
    let mut offset = 0;
    let mut read = String::new();
    loop {
        let page = fit_team_note(
            json!({"found":true,"note":{"value":&objective[offset..],"offset":offset,"nextOffset":null}}),
            |value| paged_result_fits(value, None, 320),
        ).unwrap();
        let output = mailbox_content(page.clone(), None);
        let bounded = bounded_tool_content(&output, 320);
        let parsed: Value = serde_json::from_str(bounded.as_str().unwrap()).unwrap();
        assert_eq!(parsed, page);
        read.push_str(page["note"]["value"].as_str().unwrap());
        let Some(next) = page["note"]["nextOffset"].as_u64() else {
            break;
        };
        assert_eq!(next as usize, read.len());
        assert!(next as usize > offset);
        offset = next as usize;
    }
    assert_eq!(read, objective);
}

#[tokio::test]
async fn changing_another_models_inventory_keeps_the_active_turn_bound() {
    let (root, state, _, host) =
        crate::local_models::tests::runner_fixture(LocalRuntime::Ollama, None).await;
    let active_model = crate::local_models::catalog::model_key(&host.id, "fixture");
    let (_, revision, active) = start_turn(&run_config(&root, active_model), &state).unwrap();
    let initial_probe = state.probe_epoch(&host).unwrap();
    let other = crate::local_models::catalog::curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap();
    let model = crate::local_models::catalog::ollama_package_for_host(
        &host,
        &other.model.runtime_model_id,
        &SystemHardware::default(),
    )
    .unwrap();
    state.note_installed(&revision, &model).unwrap();
    state.note_load_changed(&revision, &model, true);
    assert_eq!(
        state.probe_epoch(&host),
        Some((initial_probe.0, initial_probe.1 + 2))
    );
    assert!(!active.cancel.is_cancelled());
    revision.verify(&state).unwrap();
}

#[tokio::test]
async fn lan_ollama_uses_fresh_ps_context_only_for_the_selected_model() {
    use crate::local_models::tests::{mock_reply, mock_request, runner_fixture};

    let (_dir, state, listener, host) =
        runner_fixture(LocalRuntime::Ollama, Some(131072)).await;
    let revision = HostRevision {
        epoch: state.probe_epoch(&host).unwrap().0,
        host,
    };
    let connection = hosts::Connection::new(&revision.host, None).await.unwrap();
    let id = crate::local_models::catalog::model_key(&revision.host.id, "fixture");
    let server = async {
        for body in [
            r#"{"models":[{"model":"other","context_length":99999},{"model":"fixture","context_length":32768}]}"#,
            r#"{"models":[{"model":"other","context_length":99999},{"model":"fixture","context_length":32768}]}"#,
            r#"{"models":[{"model":"other","context_length":99999}]}"#,
            r#"{"models":[{"model":"other","context_length":99999}]}"#,
        ] {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, "/api/ps");
            mock_reply(&mut socket, "200 OK", body).await;
        }
    };
    let config = run_config(&_dir, id.clone());
    let sink: Sink = Arc::new(|_| {});
    let active = state.register_host_request(&revision).unwrap();
    let turn = Turn { admission: Some(&active), config: &config, state: &state, sink: &sink, host: None };
    let check = async {
        for (show, expected) in [
            (
                json!({"model_info":{"architecture.context_length":131072},"parameters":"num_ctx 16384"}),
                (32768, Some(32768)),
            ),
            (json!({"serving_context_length":6144}), (6144, Some(6144))),
            (json!({"parameters":"num_ctx 16384"}), (16384, Some(16384))),
            (
                json!({"modelfile":"PARAMETER num_ctx 16384"}),
                (16384, Some(16384)),
            ),
        ] {
            let context = turn.ollama_serving_context(
                &revision,
                &connection,
                &id,
                EndpointScope::Lan,
                Some(&show),
                false,
            )
            .await;
            assert_eq!(
                effective_context(Wire::Ollama, 131072, 0, EndpointScope::Lan, context),
                expected
            );
        }
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(server, check);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn ollama_serving_context_admits_and_cancels_the_authenticated_residency_request() {
    use crate::local_models::tests::{mock_request_with_authorization, runner_fixture};
    use tokio::io::AsyncReadExt;

    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let host = hosts::save_host_fixture(&state, LocalHostInput {
        id: Some(host.id.clone()),
        name: host.name.clone(),
        runtime: host.runtime,
        url: host.url.clone(),
        enabled: true,
        api_key: Some("residency-fixture-token".into()),
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    let revision = HostRevision::new(host.clone(), &lock(&state.config));
    let active = state.register_host_request(&revision).unwrap();
    let config = run_config(&dir, "fixture".into());
    let sink: Sink = Arc::new(|_| {});
    let turn = Turn { admission: Some(&active), config: &config, state: &state, sink: &sink, host: None };
    let connection = hosts::Connection::new(&host, revision.key(&state).unwrap()).await.unwrap();
    // Cancellation can precede any config change. Only admission catches it.
    let cancelled = state.register_host_request(&revision).unwrap();
    cancelled.cancel.cancel();
    let cancelled_turn = Turn { admission: Some(&cancelled), config: &config, state: &state, sink: &sink, host: None };
    assert!(revision.verify(&state).is_ok());
    assert_eq!(cancelled_turn.ollama_serving_context(
        &revision, &connection, "fixture", EndpointScope::Lan, None, false,
    ).await, None);
    assert!(tokio::time::timeout(Duration::from_millis(30), listener.accept()).await.is_err());

    let query = || turn.ollama_serving_context(&revision, &connection, "fixture", EndpointScope::Lan, None, false);
    let server = async {
        let (mut socket, path, _, authorization) = mock_request_with_authorization(&listener).await;
        assert_eq!(path, "/api/ps");
        assert_eq!(authorization.as_deref(), Some("Bearer residency-fixture-token"));
        hosts::delete_host(&state, &host.id).unwrap();
        assert_eq!(socket.read(&mut [0; 1]).await.unwrap(), 0);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(active.cancellable(async { Ok(query().await) }), server)
    }).await.unwrap();
    assert!(result.unwrap_err().contains("host was disabled"));
    assert_eq!(query().await, None);
    assert!(tokio::time::timeout(Duration::from_millis(30), listener.accept()).await.is_err());
}

#[test]
fn token_updates_only_publish_samples_when_a_monitor_is_visible() {
    let directory = Temp::new();
    let state = LocalModelsState::new(directory.0.clone()).unwrap();
    let model = &crate::local_models::catalog::curated()[0].model;
    for (enabled, pinned) in [(false, false), (true, false), (false, true)] {
        state.monitor.change(&state.dir, LocalMonitorPreferencesPatch {
            enabled: Some(enabled), pinned: Some(pinned), ..Default::default()
        }).unwrap();
        let mut meter = Meter::new(&state, "cadence", model, false, 0);
        meter.start_round(&[], &[]);
        let initial = state.inference_view.load();
        let start = meter.round_started;
        for delta in 0..1000 {
            meter.observe(4, start + Duration::from_micros(delta));
            assert!(Arc::ptr_eq(&state.inference_view.load(), &initial));
        }
        let telemetry = state.displayed_telemetry();
        assert!(telemetry.last_token_at_ms.is_some());
        assert_eq!(telemetry.generated_tokens, 1000);
        assert!(telemetry.ttft_ms.is_some());
        assert_eq!(telemetry.status, LocalMonitorStatus::Generating);
        meter.observe(4, start + RATE_INTERVAL);
        let sample = state.inference_view.load();
        assert_eq!(Arc::ptr_eq(&sample, &initial), !enabled && !pinned);
        for delta in 1..1000 {
            meter.observe(4, start + RATE_INTERVAL + Duration::from_micros(delta));
            assert!(Arc::ptr_eq(&state.inference_view.load(), &sample));
        }
        meter.finish_round();
        assert_eq!(state.displayed_telemetry().generated_tokens, 2000);
    }
}

#[test]
fn unknown_compatible_endpoint_context_is_not_reported_as_server_capacity() {
    assert_eq!(
        effective_context(Wire::Openai, 0, 0, EndpointScope::Lan, None),
        (16384, None)
    );
    assert_eq!(
        effective_context(Wire::Openai, 8192, 0, EndpointScope::Lan, None),
        (8192, Some(8192))
    );
}

#[test]
fn completion_rate_stays_estimated_when_only_client_timing_is_available() {
    let directory = Temp::new();
    let state = LocalModelsState::new(directory.0.clone()).unwrap();
    let model = crate::local_models::catalog::curated()[0].model.clone();
    let mut meter = Meter::new(&state, "test", &model, false, 0);
    meter.start_round(&[], &[]);
    meter.observe(8, Instant::now());
    meter.first = Some(Instant::now() - Duration::from_secs(1));
    meter.usage(Wire::Openai, &json!({"usage":{"completion_tokens":10}}));
    meter.finish_round();
    assert_eq!(meter.telemetry.generated_tokens, 10);
    assert!(meter.telemetry.tokens_per_sec > 0.0 && meter.telemetry.tokens_per_sec_estimated);
    meter.usage(
        Wire::Ollama,
        &json!({"eval_count":10,"eval_duration":1_000_000_000_u64}),
    );
    meter.finish_round();
    assert_eq!(meter.telemetry.tokens_per_sec, 10.0);
    assert!(!meter.telemetry.tokens_per_sec_estimated);
}
