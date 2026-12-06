use super::*;

#[test]
fn telemetry_measures_first_token_and_bounded_rate_history() {
    use crate::local_models::runner::{token_rate, Meter};
    use std::time::{Duration, Instant};
    let temp = Temp::new();
    let state = crate::local_models::LocalModelsState::new(temp.0.clone()).unwrap();
    let mut meter = Meter::new(&state, "task", &curated()[0].model, false, 0);
    let t0 = Instant::now();
    meter.observe(8, t0 + Duration::from_millis(120));
    assert!((120..=150).contains(&meter.telemetry.ttft_ms.unwrap()));
    assert_eq!(meter.telemetry.status, LocalMonitorStatus::Generating);
    for n in 1..=40 {
        meter.observe(20, t0 + Duration::from_millis(120 + 250 * n));
    }
    assert_eq!(meter.telemetry.tps_history.len(), 32);
    assert_eq!(meter.telemetry.tokens_per_sec, 20.0);
    assert_eq!(meter.telemetry.peak_tokens_per_sec, 28.0);
    assert_eq!(meter.telemetry.generated_tokens, 202);
    assert_eq!(token_rate(Some(42), Some(2_000_000_000)), Some(21.0));
    assert_eq!(token_rate(Some(42), Some(0)), None);
}

#[test]
fn detached_monitor_permission_and_channel_contract() {
    use crate::local_models::monitor_window::LocalMonitorChannelEvent;
    let capability: serde_json::Value =
        serde_json::from_str(include_str!("../../../capabilities/local-monitor.json")).unwrap();
    assert_eq!(
        capability["permissions"],
        serde_json::json!(["core:window:allow-start-dragging"])
    );
    let event = serde_json::to_value(LocalMonitorChannelEvent::Preferences {
        preferences: LocalMonitorPreferences::default(),
    })
    .unwrap();
    assert_eq!(event["kind"], "preferences");
    assert_eq!(event["preferences"]["keepOnScreen"], true);
}

#[test]
fn monitor_hud_and_pinning_are_independent_across_restart() {
    use crate::local_models::monitor_window::Monitor;
    let dir = Temp::new();
    let monitor = Monitor::new(&dir.0);
    let patch = |enabled, pinned| LocalMonitorPreferencesPatch {
        enabled,
        pinned,
        ..Default::default()
    };
    let prefs = monitor.change(&dir.0, patch(None, Some(true))).unwrap();
    assert!(prefs.pinned && !prefs.enabled);
    monitor.change(&dir.0, patch(Some(true), None)).unwrap();
    let prefs = monitor.change(&dir.0, patch(Some(false), None)).unwrap();
    assert!(prefs.pinned && !prefs.enabled);
    let prefs = Monitor::new(&dir.0).preferences();
    assert!(prefs.pinned && !prefs.enabled);
}

#[test]
fn monitor_keeps_other_runs_active_and_has_optimistic_residency() {
    use crate::local_models::{runner::Meter, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    state.monitor.change(&state.dir, LocalMonitorPreferencesPatch {
        enabled: Some(true), ..Default::default()
    }).unwrap();
    let model = &curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap()
        .model;
    let mut a = Meter::new(&state, "first", model, false, 0);
    let mut b = Meter::new(&state, "second", model, false, 0);
    for phase in [
        LocalMonitorStatus::Loading,
        LocalMonitorStatus::Prefilling,
        LocalMonitorStatus::ToolUse,
    ] {
        a.telemetry.status = phase;
        b.telemetry.status = phase;
        state.publish_telemetry("first", a.telemetry.clone());
        state.publish_telemetry("second", b.telemetry.clone());
        assert!(state
            .loaded_models()
            .iter()
            .any(|entry| entry.model_id == model.id && entry.can_unload));
    }
    let sample_time = std::time::Instant::now() + std::time::Duration::from_millis(250);
    a.observe(8, sample_time);
    b.observe(8, sample_time);
    assert!(state
        .loaded_models()
        .iter()
        .any(|entry| entry.model_id == model.id));
    state.finish_telemetry("second", crate::local_models::RunOutcome::Completed, None);
    let telemetry = state.displayed_telemetry();
    assert_eq!(telemetry.session_id.as_deref(), Some("first"));
    assert_eq!(telemetry.status, LocalMonitorStatus::Generating);
    assert!(state
        .loaded_models()
        .iter()
        .any(|entry| entry.model_id == model.id));
    state.finish_telemetry("first", crate::local_models::RunOutcome::Completed, None);
    assert_eq!(state.displayed_telemetry().status, LocalMonitorStatus::Idle);
    assert!(!state.loaded_models().is_empty());
    let host = state.host(&model.host_id).unwrap();
    state
        .record_probe(
            &host,
            state.probe_epoch(&host).unwrap(),
            crate::local_models::hosts::Probe {
                residency_probe_started: Some(std::time::Instant::now()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(state.loaded_models().is_empty());
}

#[test]
fn monitor_zeroes_stalled_generation_rate_and_ages_probe_timestamp() {
    use crate::local_models::LocalModelsState;
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    assert_eq!(
        state
            .last_checked_at_ms
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    state.note_checked();
    assert!(
        state
            .last_checked_at_ms
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    );
    state.publish_telemetry(
        "test",
        LocalInferenceTelemetry {
            status: LocalMonitorStatus::Generating,
            last_token_at_ms: Some(crate::local_models::now_ms().saturating_sub(2501)),
            tokens_per_sec: 18.0,
            generated_tokens: 8,
            tokens_per_sec_estimated: true,
            ..Default::default()
        },
    );
    let display = state.displayed_telemetry();
    assert_eq!(display.tokens_per_sec, 0.0);
    assert!(display.tokens_per_sec_estimated);
    assert!(display.stalled);
    state.publish_telemetry(
        "test",
        LocalInferenceTelemetry {
            tokens_per_sec: 0.0,
            generated_tokens: 1,
            ..display.clone()
        },
    );
    assert!(state.displayed_telemetry().stalled);
    state.publish_telemetry(
        "test",
        LocalInferenceTelemetry {
            last_token_at_ms: Some(crate::local_models::now_ms()),
            ..display
        },
    );
    assert!(!state.displayed_telemetry().stalled);

    let model = &curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .unwrap()
        .model;
    let _meter = crate::local_models::runner::Meter::new(&state, "mlx", model, false, 0);
    assert!(state
        .loaded_models()
        .iter()
        .any(|entry| entry.host_id == model.host_id && !entry.can_unload));
}

#[test]
fn newer_ollama_residency_probe_preserves_overlapping_inventory() {
    use crate::local_models::{hosts, LocalModelsState};
    use std::time::{Duration, Instant};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let host = state.host(hosts::OLLAMA).unwrap();
    let epoch = state.probe_epoch(&host).unwrap();
    let started = Instant::now();
    let mut inventory = hosts::Probe {
        inventory_probe_started_at_ms: 1,
        inventory_probe_started: Some(started),
        result: LocalHostTestResult {
            ok: true,
            ..Default::default()
        },
        models: vec![hosts::Discovered::new("overlapping-model".into())],
        ..Default::default()
    };
    inventory.set_residency(started, 1, None);
    hosts::commit_ollama_loaded(
        &state,
        &host,
        epoch,
        started + Duration::from_millis(1),
        2,
        Some(vec![]),
    );
    assert!(state.record_probe(&host, epoch, inventory).unwrap());
    assert!(state.discovered_model(&host, "overlapping-model").is_some());
    let probes = crate::local_models::lock(&state.probes);
    let probe = &probes[&host.id];
    assert_eq!(probe.inventory_probe_started_at_ms, 1);
    assert_eq!(probe.residency_probe_started_at_ms, 2);
    assert!(!probe.residency_stale);
}

#[test]
fn only_host_config_changes_invalidate_provisional_residency() {
    use crate::local_models::{hosts, runner::Meter, LocalModelsState, RunOutcome};
    use std::time::Instant;
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let host = state.host(hosts::OLLAMA).unwrap();
    let epoch = state.probe_epoch(&host).unwrap();
    let mut models = curated()
        .iter()
        .filter(|entry| entry.builtin_host() == hosts::OLLAMA);
    let first = &models.next().unwrap().model;
    let second = &models.next().unwrap().model;
    let mut completed = Meter::new(&state, "completed", first, false, epoch.0);
    completed.observe(8, Instant::now());
    state.finish_telemetry("completed", RunOutcome::Completed, None);
    let mut running = Meter::new(&state, "running", second, false, epoch.0);
    running.observe(8, Instant::now());
    assert_eq!(state.loaded_models().len(), 2);

    let save = |enabled, name: &str| {
        hosts::save_host_fixture(
            &state,
            LocalHostInput {
                id: Some(host.id.clone()),
                name: name.into(),
                runtime: host.runtime,
                url: host.url.clone(),
                enabled,
                api_key: None,
                clear_api_key: None,
                allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
            },
        )
        .unwrap()
    };
    save(true, "Renamed host");
    assert_eq!(state.loaded_models().len(), 2);
    let current = save(false, "Disabled host");
    assert!(state.probe_epoch(&current).is_none());
    running.observe(8, Instant::now());
    state.finish_telemetry("running", RunOutcome::Completed, None);
    assert!(state.loaded_models().is_empty());
    save(true, "Re-enabled host");
    assert!(state.loaded_models().is_empty());
}

#[tokio::test]
async fn successful_inventory_with_failed_ollama_ps_marks_monitor_refresh_incomplete() {
    use crate::local_models::hosts;
    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let epoch = state.probe_epoch(&host).unwrap();
    let server = async {
        for _ in 0..4 {
            let (mut socket, path, _) = mock_request(&listener).await;
            let (status, body) = match path.as_str() {
                "/api/version" => ("200 OK", r#"{"version":"fixture"}"#),
                "/api/tags" => ("200 OK", r#"{"models":[{"model":"discovered"}]}"#),
                "/api/ps" => ("500 Internal Server Error", "{}"),
                "/api/show" => ("200 OK", r#"{"capabilities":["completion"]}"#),
                _ => panic!("unexpected request {path}"),
            };
            mock_reply(&mut socket, status, body).await;
        }
    };
    let (probe, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(hosts::probe_host(&host, None), server)
    })
    .await
    .unwrap();
    assert!(probe.result.ok && probe.residency_stale);
    assert!(state.record_probe(&host, epoch, probe).unwrap());
    assert!(state.discovered_model(&host, "discovered").is_some());
    let snapshot = crate::local_models::monitor_window::snapshot(&state);
    assert!(snapshot.refresh_incomplete);
    let note = snapshot.refresh_note.unwrap();
    assert!(note.contains("/api/ps") && note.contains(&host.name));
    hosts::commit_ollama_loaded(
        &state,
        &host,
        epoch,
        std::time::Instant::now(),
        crate::local_models::now_ms(),
        Some(vec![]),
    );
    assert!(!crate::local_models::monitor_window::snapshot(&state).refresh_incomplete);
}

#[test]
fn local_monitor_cancel_does_not_publish_residency_and_handoffs_expire() {
    use crate::local_models::{runner::Meter, LocalModelsState, RunOutcome};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let model = &curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap()
        .model;
    let _ = Meter::new(&state, "cancelled", model, false, 0);
    state.finish_telemetry("cancelled", RunOutcome::Cancelled, None);
    assert!(state.loaded_models().is_empty());
    let _ = Meter::new(&state, "failed", model, false, 0);
    state.finish_telemetry("failed", RunOutcome::Failed, None);
    assert!(state.loaded_models().is_empty());

    let mut meter = Meter::new(&state, "completed", model, false, 0);
    meter.observe(8, std::time::Instant::now());
    state.finish_telemetry("completed", RunOutcome::Completed, None);
    assert!(!state.loaded_models().is_empty());
    let mut runs = crate::local_models::lock(&state.telemetry);
    runs.recent_resident.get_mut(&model.id).unwrap().0 -= std::time::Duration::from_secs(20);
    state.publish_inference_view(&mut runs);
    assert!(state.loaded_models().is_empty());
}

#[tokio::test]
async fn lan_ollama_serving_context_controls_budget_and_telemetry_independently_of_residency() {
    use crate::local_models::{
        hosts,
        runner::{effective_context, Meter, Wire},
    };
    use serde_json::json;

    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let show = json!({
        "serving_context_length":4096,
        "modelfile":"FROM fixture\nPARAMETER num_ctx 6144",
        "model_info":{"general.architecture":"llama","llama.context_length":131072}
    });
    assert_eq!(hosts::ollama_num_ctx(&show), Some(4096));
    assert_eq!(
        hosts::ollama_num_ctx(&json!({"modelfile":"FROM fixture\nPARAMETER num_ctx 16384"})),
        Some(16384)
    );
    assert_eq!(
        hosts::ollama_num_ctx(&json!({"parameters":"temperature 0.3\nnum_ctx 6144"})),
        Some(6144)
    );
    assert_eq!(
        hosts::ollama_num_ctx(&json!({"parameters":{"num_ctx":8192}})),
        Some(8192)
    );

    let server = async {
        let (mut socket, route, _) = mock_request(&listener).await;
        assert_eq!(route, "/api/ps");
        mock_reply(
            &mut socket,
            "200 OK",
            r#"{"models":[{"model":"fixture","context_length":32768}]}"#,
        )
        .await;
    };
    let revision = crate::local_models::HostRevision::new(host.clone(), &state.config_snapshot_for_test());
    tokio::join!(hosts::refresh_ollama_loaded(&state, &revision), server);
    assert_eq!(state.loaded_models()[0].context_window, Some(32768));
    let (budget, context_window) = effective_context(
        Wire::Ollama,
        131072,
        0,
        EndpointScope::Lan,
        hosts::ollama_num_ctx(&show),
    );
    assert_eq!(budget, 4096);
    let mut model = state.model(&model_key(&host.id, "fixture"), None).unwrap();
    model.context_window = context_window.unwrap();
    let _meter = Meter::new(&state, "lan-context", &model, false, 0);
    assert_eq!(state.displayed_telemetry().context_window, Some(4096));
}

#[test]
fn monitor_reports_refresh_timeout_coverage() {
    use crate::local_models::monitor_window::refresh_note;
    assert_eq!(refresh_note(0), None);
    assert_eq!(
        refresh_note(1).as_deref(),
        Some("Timed out waiting for 1 slow host")
    );
    assert_eq!(
        refresh_note(2).as_deref(),
        Some("Timed out waiting for 2 slow hosts")
    );
}

#[test]
fn lan_catalog_offer_preserves_local_memory_fit_and_ollama_residency_status() {
    use crate::local_models::{catalog, hosts, LocalModelsState};

    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let host = hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: None,
            name: "LAN Ollama".into(),
            runtime: LocalRuntime::Ollama,
            url: "http://192.168.1.25:11434".into(),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    let epoch = state.probe_epoch(&host).unwrap();
    assert!(hosts::host_info(&state, &host).residency_stale);
    let mut probe = hosts::Probe::default();
    probe.result.ok = true;
    probe.set_residency(std::time::Instant::now(), crate::local_models::now_ms(), None);
    state.record_probe(&host, epoch, probe).unwrap();
    assert!(hosts::host_info(&state, &host).residency_stale);

    let offer = catalog::models(
        &state,
        &SystemHardware {
            total_ram_bytes: 16 * GIB,
            available_ram_bytes: 16 * GIB,
            unified_memory: true,
            ..Default::default()
        },
    )
    .into_iter()
    .find(|model| model.id == "ollama-offer/llama3.3:70b")
    .unwrap();
    assert!(!offer.installed);
    assert_eq!(offer.host_id, host.id);
    assert_eq!(offer.compatibility.tier, CompatibilityTier::Unknown);
    assert_eq!(offer.compatibility.label, "Unknown fit");
    assert_eq!(offer.local_compatibility.tier, CompatibilityTier::Incompatible);
    assert_eq!(serde_json::to_value(offer).unwrap()["localCompatibility"]["tier"], "incompatible");

    hosts::commit_ollama_loaded(
        &state,
        &host,
        state.probe_epoch(&host).unwrap(),
        std::time::Instant::now(),
        crate::local_models::now_ms(),
        Some(Vec::new()),
    );
    let info = hosts::host_info(&state, &host);
    assert!(!info.residency_stale);
    assert_eq!(serde_json::to_value(info).unwrap()["residencyStale"], false);
}

#[tokio::test]
async fn confirmed_ollama_load_refreshes_the_host_residency() {
    use crate::local_models::{hosts, installer, selected_model};

    let (_dir, state, listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let (model, revision) =
        selected_model(&state, &model_key(&host.id, "fixture"), None, None).unwrap();
    let serve = async {
        for (expected, reply) in [
            ("/api/show", r#"{"model_info":{"general.architecture":"qwen3"}}"#),
            ("/api/generate", r#"{"done":true,"done_reason":"load"}"#),
            ("/api/ps", r#"{"models":[{"name":"fixture","size":1024}]}"#),
        ] {
            let (mut socket, path, _) = mock_request(&listener).await;
            assert_eq!(path, expected);
            mock_reply(&mut socket, "200 OK", reply).await;
        }
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(installer::set_loaded(&state, &model, &revision, true, false, None), serve)
    })
    .await
    .unwrap();
    result.unwrap();
    assert!(!hosts::host_info(&state, &host).residency_stale);
    assert_eq!(state.loaded_models()[0].model_id, model.id);
}

#[test]
fn targeted_discovery_only_selects_the_requested_enabled_host_and_reports_residency_support() {
    use crate::local_models::{hosts, LocalModelsState};

    let temp = Temp::new();
    let state = LocalModelsState::new(temp.0.clone()).unwrap();
    let save = |address, runtime, enabled| hosts::save_host_fixture(&state, LocalHostInput {
        id: None,
        name: "Network fixture".into(),
        runtime,
        url: format!("http://192.168.1.{address}:1234"),
        enabled,
        api_key: None,
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    let openai = save(101, LocalRuntime::Openai, true);
    let ollama = save(102, LocalRuntime::Ollama, true);
    let disabled = save(103, LocalRuntime::Ollama, false);
    let targeted = state.discovery_hosts(false, Some(&openai.id));
    assert_eq!(targeted.len(), 1);
    assert_eq!(targeted[0].id, openai.id);
    assert!(state.discovery_hosts(false, Some(&disabled.id)).is_empty());
    assert!(state.discovery_hosts(true, Some(&openai.id)).iter().any(|host| host.id == ollama.id));
    let info = state.host_infos();
    assert!(!info.iter().find(|host| host.id == openai.id).unwrap().residency_supported);
    assert!(info.iter().find(|host| host.id == ollama.id).unwrap().residency_supported);
}

#[test]
fn only_managed_mlx_and_ollama_report_residency_support() {
    use crate::local_models::{hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let lan = hosts::save_host_fixture(&state, LocalHostInput {
        id: None, name: "LAN MLX".into(), runtime: LocalRuntime::Mlx,
        url: "http://192.168.12.34:8080".into(), enabled: true,
        api_key: None, clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    let mut probe = hosts::Probe::default();
    probe.result.ok = true;
    state.record_probe(&lan, state.probe_epoch(&lan).unwrap(), probe).unwrap();
    assert!(!hosts::host_info(&state, &lan).residency_supported);
    for id in [hosts::MLX, hosts::OLLAMA] {
        assert!(hosts::host_info(&state, &state.host(id).unwrap()).residency_supported);
    }
}

#[tokio::test]
async fn post_turn_residency_keeps_the_original_host_revision_after_cleanup() {
    use std::time::Duration;
    use crate::local_models::{hosts, runner::Meter, HostRevision, RunOutcome};
    let (_dir, state, original, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let revision = HostRevision::new(host.clone(), &state.config_snapshot_for_test());
    let model = state.model(&model_key(&host.id, "fixture"), None).unwrap();
    let _meter = Meter::new(&state, "test", &model, false, revision.epoch);
    let cleanup = state.finish_telemetry("test", RunOutcome::Completed, Some(&revision)).unwrap();
    let replacement = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let changed = hosts::save_host_fixture(&state, LocalHostInput {
        id: Some(host.id.clone()), name: host.name.clone(), runtime: host.runtime,
        url: format!("http://{}", replacement.local_addr().unwrap()), enabled: true,
        api_key: Some("replacement-residency-fixture-key".into()), clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    }).unwrap();
    assert_ne!(cleanup.host.url, changed.url);
    hosts::refresh_ollama_loaded(&state, &cleanup).await;
    for listener in [&original, &replacement] {
        assert!(tokio::time::timeout(Duration::from_millis(30), listener.accept()).await.is_err());
    }
    hosts::delete_host(&state, &host.id).unwrap();
}
