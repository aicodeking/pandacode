use super::*;

#[test]
fn compatibility_accounts_for_capacity_pressure_and_active_weights() {
    let mut model = curated()
        .iter()
        .find(|m| m.runtime == LocalCatalogRuntime::Mlx)
        .unwrap()
        .model
        .clone();
    model.download_bytes = 16 * GIB;
    model.ram_required_bytes = 19 * GIB;
    let mut hardware = SystemHardware {
        total_ram_bytes: 64 * GIB,
        available_ram_bytes: 52 * GIB,
        mlx_supported: true,
        unified_memory: true,
        bandwidth_gbs: Some(273.0),
        ..Default::default()
    };
    model.active_params_billions = Some(model.params_billions);
    let dense = evaluate_compatibility(&model, &hardware, EndpointScope::Loopback);
    assert_eq!(dense.tier, CompatibilityTier::Great);
    model.active_params_billions = Some(model.params_billions / 5.0);
    let moe = evaluate_compatibility(&model, &hardware, EndpointScope::Loopback);
    assert!(moe.estimated_tok_per_sec.unwrap() > dense.estimated_tok_per_sec.unwrap() * 4.0);
    hardware.available_ram_bytes = 23 * GIB;
    assert_eq!(
        evaluate_compatibility(&model, &hardware, EndpointScope::Loopback).tier,
        CompatibilityTier::Good
    );
    hardware.available_ram_bytes = 8 * GIB;
    assert_eq!(
        evaluate_compatibility(&model, &hardware, EndpointScope::Loopback).tier,
        CompatibilityTier::Tight
    );
    hardware.total_ram_bytes = 16 * GIB;
    assert_eq!(
        evaluate_compatibility(&model, &hardware, EndpointScope::Loopback).tier,
        CompatibilityTier::Incompatible
    );
    assert_eq!(apple_bandwidth("Apple M3 Ultra", 64 * GIB), Some(819.0));
    assert_eq!(apple_bandwidth("Apple M4 Max", 64 * GIB), Some(546.0));
}

#[test]
fn discrete_gpu_fit_and_speed_share_the_available_vram_budget() {
    let mut model = curated().iter().find(|entry| entry.runtime == LocalCatalogRuntime::Ollama).unwrap().model.clone();
    model.download_bytes = 22 * GIB;
    model.ram_required_bytes = 28 * GIB;
    model.active_params_billions = None;
    let mut hw = SystemHardware {
        total_ram_bytes: 64 * GIB, available_ram_bytes: 48 * GIB,
        gpu_name: Some("NVIDIA RTX 5090".into()), gpu_vram_bytes: Some(32 * GIB),
        ..Default::default()
    };
    let unknown = evaluate_compatibility(&model, &hw, EndpointScope::Loopback);
    let expected = 0.85 * 32.0 / 28.0;
    let speed = 0.55e9 / (22 * GIB) as f64 / (expected / 1792.0 + (1.0 - expected) / 36.0);
    assert!(!unknown.fits_in_gpu);
    assert!((unknown.estimated_tok_per_sec.unwrap() - speed).abs() < 0.01);
    hw.gpu_vram_used_bytes = Some(30 * GIB);
    let busy = evaluate_compatibility(&model, &hw, EndpointScope::Loopback);
    assert!(!busy.fits_in_gpu);
    assert!(busy.estimated_tok_per_sec.unwrap() < unknown.estimated_tok_per_sec.unwrap() / 4.0);
    hw.gpu_vram_used_bytes = Some(0);
    let available = evaluate_compatibility(&model, &hw, EndpointScope::Loopback);
    assert!(available.fits_in_gpu);
    assert!(available.estimated_tok_per_sec.unwrap() > unknown.estimated_tok_per_sec.unwrap());
}

#[test]
fn lan_discrete_vram_estimates_partial_offload() {
    let mut model = curated().iter().find(|row| row.runtime == LocalCatalogRuntime::Ollama).unwrap().model.clone();
    model.download_bytes = 70 * GIB;
    model.ram_required_bytes = 70 * GIB;
    model.active_params_billions = None;
    let unified = crate::local_models::hardware::evaluate_lan(&model, Some(128.0), Some(1008.0), None);
    let discrete = crate::local_models::hardware::evaluate_lan(&model, Some(128.0), Some(1008.0), Some(24));
    assert_eq!(unified.tier, CompatibilityTier::Great);
    assert_eq!(discrete.tier, CompatibilityTier::Good);
    assert!(!discrete.fits_in_gpu);
    assert!(discrete.estimated_tok_per_sec.unwrap() < unified.estimated_tok_per_sec.unwrap() / 5.0);
}

#[test]
fn local_picker_metadata_is_flat_and_nonlocal_metadata_is_omitted() {
    let mut model = crate::providers::ModelInfo {
        id: "fixture".into(), name: "Fixture".into(), description: String::new(),
        reasoning_efforts: vec![], default_reasoning_effort: None, speed_tiers: vec![],
        context_window: None, max_output_tokens: None, local: None,
        ..crate::providers::ModelInfo::default()
    };
    assert!(serde_json::to_value(&model).unwrap().get("localRuntime").is_none());
    model.local = Some(crate::providers::LocalModelMeta {
        local_runtime: "ollama".into(), local_host_name: "Workbench".into(),
        local_host_scope: "lan".into(), local_host_builtin: false,
    });
    let dto = serde_json::to_value(model).unwrap();
    assert_eq!(dto["localRuntime"], "ollama");
    assert_eq!(dto["localHostName"], "Workbench");
    assert_eq!(dto["localHostScope"], "lan");
    assert_eq!(dto["localHostBuiltin"], false);
    assert!(dto.get("local").is_none());
}

#[test]
fn lan_catalog_uses_saved_host_capacity_independently_of_local_memory() {
    use crate::local_models::{catalog, hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let input = LocalHostInput {
        id: None, name: "LAN workstation".into(), runtime: LocalRuntime::Ollama,
        url: "http://192.168.50.1:11434".into(), enabled: true, api_key: None, clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: Some(128.0), hardware_bandwidth_gbs: Some(400.0), hardware_vram_gb: None,
    };
    for invalid in [0.0, f64::INFINITY, f64::NAN, 16_385.0] {
        assert!(hosts::save_host_fixture(&state, LocalHostInput {
            hardware_ram_gb: Some(invalid), ..input.clone()
        }).is_err());
    }
    for invalid in [0, 4097] {
        assert!(hosts::save_host_fixture(&state, LocalHostInput {
            hardware_vram_gb: Some(invalid), ..input.clone()
        }).is_err());
    }
    let host = hosts::save_host_fixture(&state, input).unwrap();
    let host_info = hosts::host_info(&state, &host);
    assert_eq!(host_info.hardware_ram_gb, Some(128.0));
    assert_eq!(host_info.hardware_bandwidth_gbs, Some(400.0));
    let artifact = curated().iter().find(|entry| entry.runtime == LocalCatalogRuntime::Ollama).unwrap();
    let mut probe = hosts::Probe::default();
    probe.result.ok = true;
    state.record_probe(&host, state.probe_epoch(&host).unwrap(), probe).unwrap();
    let local = SystemHardware { total_ram_bytes: GIB, available_ram_bytes: GIB,
        unified_memory: true, ..Default::default() };
    let models = catalog::models(&state, &local);
    let model = models.iter().find(|model| model.runtime_model_id == artifact.model.runtime_model_id).unwrap();
    assert_eq!(model.host_id, host.id);
    assert_eq!(model.local_compatibility.tier, CompatibilityTier::Incompatible);
    assert_eq!(model.compatibility.tier, CompatibilityTier::Great);
    assert!(model.compatibility.estimated_tok_per_sec.unwrap() > 0.0);
}

#[test]
fn catalog_has_stable_unique_keys_and_ranked_complete_metadata() {
    let rows = curated();
    assert!(rows.len() >= 30);
    assert!(
        rows.iter()
            .filter(|m| m.runtime == LocalCatalogRuntime::Mlx)
            .count()
            >= 10
    );
    let mut keys = std::collections::HashSet::new();
    for row in rows {
        let model = &row.model;
        assert!(keys.insert(model_key(row.builtin_host(), &model.runtime_model_id)));
        assert!(model.popularity_rank > 0);
        assert!(model.context_window >= 4_096);
        assert!(model.active_params_billions.unwrap() <= model.params_billions);
        assert!(model.ram_required_bytes >= model.download_bytes);
        assert!(model.trending_score >= 0.0);
        assert!(!model.license.is_empty());
    }
}

#[test]
fn unknown_vram_uses_system_memory_without_declaring_a_false_incompatibility() {
    use crate::local_models::hardware::evaluate_with_undetected_vram;
    let mut model = curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap()
        .model
        .clone();
    model.download_bytes = 10 * GIB;
    model.ram_required_bytes = 15 * GIB;
    let mut hw = SystemHardware {
        total_ram_bytes: 16 * GIB,
        available_ram_bytes: 16 * GIB,
        ..Default::default()
    };
    let fit = evaluate_with_undetected_vram(&model, &hw, EndpointScope::Loopback, true);
    assert_eq!(fit.tier, CompatibilityTier::Tight);
    assert_eq!(fit.reason, "GPU VRAM undetected; estimated from system RAM");
    hw.total_ram_bytes = 32 * GIB;
    assert_eq!(
        evaluate_with_undetected_vram(&model, &hw, EndpointScope::Loopback, true).tier,
        CompatibilityTier::Good
    );
    hw.total_ram_bytes = 16 * GIB;
    model.ram_required_bytes = 20 * GIB;
    let fit = evaluate_with_undetected_vram(&model, &hw, EndpointScope::Loopback, true);
    assert_eq!(fit.tier, CompatibilityTier::Tight);
    assert_eq!(fit.label, "GPU VRAM unknown");
    assert!(fit.reason.contains("20 GB VRAM or system RAM"));
}

#[test]
fn disabled_builtin_hosts_keep_bundled_catalog_rows() {
    use crate::local_models::{catalog, hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    for mut host in hosts::builtins() {
        host.enabled = false;
        let mut config = crate::local_models::lock(&state.config);
        config.builtin_overrides.insert(host.id.clone(), host);
        state.publish_monitor(&config);
    }
    let models = catalog::models(&state, &SystemHardware::default());
    for host in [hosts::OLLAMA, hosts::MLX] {
        assert!(state
            .host_infos()
            .iter()
            .any(|info| info.id == host && !info.enabled));
        assert!(models
            .iter()
            .any(|model| model.host_id == host && !model.installed));
        let model = models.iter().find(|model| model.host_id == host).unwrap();
        assert!(state
            .model(&model.id, None)
            .unwrap_err()
            .contains("disabled"));
    }
}

#[test]
fn live_mlx_downloads_reorder_bundled_slots_without_changing_ollama_ranks() {
    use serde_json::json;

    let dir = Temp::new();
    let mut mlx = curated()
        .iter()
        .filter(|entry| entry.runtime == LocalCatalogRuntime::Mlx);
    let [first, second, unrefreshed] = std::array::from_fn(|_| &mlx.next().unwrap().model);
    let ids = [&first.runtime_model_id, &second.runtime_model_id];
    let overlay = json!({
        "refreshedAtMs": crate::storage::now(),
        "stats": {
            (ids[0]): {"id": ids[0], "trendingScore": 2, "downloadsCount": 1},
            (ids[1]): {"id": ids[1], "trendingScore": 1, "downloadsCount": 20}
        }
    });
    std::fs::write(dir.0.join("local-models-catalog.json"), overlay.to_string()).unwrap();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let models = crate::local_models::catalog::models(&state, &SystemHardware::default());
    let rank = |entry: &LocalCatalogModel| {
        models
            .iter()
            .find(|model| {
                model.runtime == entry.runtime && model.runtime_model_id == entry.runtime_model_id
            })
            .unwrap()
            .popularity_rank
    };
    assert!(first.popularity_rank < second.popularity_rank);
    assert_eq!(rank(second), first.popularity_rank);
    assert_eq!(rank(first), second.popularity_rank);
    assert_eq!(rank(unrefreshed), unrefreshed.popularity_rank);

    let ollama = curated()
        .iter()
        .find(|entry| {
            entry.runtime == LocalCatalogRuntime::Ollama
                && (first.popularity_rank..second.popularity_rank)
                    .contains(&entry.model.popularity_rank)
        })
        .unwrap();
    assert_eq!(rank(&ollama.model), ollama.model.popularity_rank);
    assert!(rank(second) < rank(&ollama.model) && rank(&ollama.model) < rank(first));
    let trending = |entry: &LocalCatalogModel| {
        models
            .iter()
            .find(|model| {
                model.runtime == entry.runtime && model.runtime_model_id == entry.runtime_model_id
            })
            .unwrap()
            .trending_score
    };
    assert_eq!([trending(first), trending(second)], [100.0, 50.0]);
}

#[tokio::test]
async fn choosing_default_validates_live_inventory_even_if_the_catalog_is_stale() {
    let (_dir, state, _listener, host) = runner_fixture(LocalRuntime::Ollama, None).await;
    let key = model_key(&host.id, "fixture");
    assert!(state.model(&key, None).unwrap().installed);
    state.set_default_model(Some(key.clone())).unwrap();
    state.set_default_model(None).unwrap();
    // Simulate a selection waiting on the config lock behind a host inventory change.
    // The old published view can still be held by the caller.
    crate::local_models::lock(&state.config).inventory.remove(&host.id);
    assert!(state.model(&key, None).unwrap().installed);
    assert!(state.set_default_model(Some(key)).unwrap_err().contains("Install the model"));
    assert!(crate::local_models::hosts::Config::load(&state.dir).unwrap().default_model_key.is_none());
}

#[test]
fn four_lan_ollama_hosts_do_not_crowd_mlx_out_of_the_bundled_catalog() {
    let dir = Temp::new();
    let state = crate::local_models::LocalModelsState::new(dir.0.clone()).unwrap();
    let ranked = || {
        let mut rows = crate::local_models::catalog::models(&state, &SystemHardware::default());
        rows.sort_by_key(|row| row.popularity_rank);
        rows
    };
    let mlx_top_40 = |rows: &[LocalCatalogModel]| {
        rows.iter()
            .take(40)
            .filter(|row| row.runtime == LocalRuntime::Mlx)
            .count()
    };
    let baseline = ranked();
    let ollama = baseline
        .iter()
        .find(|row| row.runtime == LocalRuntime::Ollama)
        .unwrap();
    for octet in 1..=4 {
        let host = crate::local_models::hosts::save_host_fixture(
            &state,
            LocalHostInput {
                id: None,
                name: format!("LAN {octet}"),
                runtime: LocalRuntime::Ollama,
                url: format!("http://192.168.0.{octet}:11434"),
                enabled: true,
                api_key: None,
                clear_api_key: None,
                allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
            },
        )
        .unwrap();
        if octet == 1 {
            state.remember_discovered(
                &host,
                state.probe_epoch(&host).unwrap(),
                crate::local_models::hosts::Discovered::new(ollama.runtime_model_id.clone()),
            ).unwrap();
        }
    }
    let rows = ranked();
    assert_eq!(rows.len(), baseline.len() + 1);
    assert_eq!(
        rows.iter()
            .filter(|row| !row.installed && row.runtime_model_id == ollama.runtime_model_id)
            .count(),
        1
    );
    assert!(mlx_top_40(&rows) >= mlx_top_40(&baseline).saturating_sub(1));
}

#[test]
fn curated_ollama_offer_survives_installation_on_either_endpoint() {
    use crate::local_models::{catalog, hosts, LocalModelsState};
    let dir = Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let local = state.host(hosts::OLLAMA).unwrap();
    let office = hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: None,
            name: "Office Studio".into(),
            runtime: LocalRuntime::Ollama,
            url: "http://192.168.1.25:11434".into(),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    let mut probe = hosts::Probe::default();
    probe.result.ok = true;
    state
        .record_probe(&office, state.probe_epoch(&office).unwrap(), probe)
        .unwrap();
    let id = &curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Ollama)
        .unwrap()
        .model
        .runtime_model_id;
    for host in [local, office] {
        state
            .remember_discovered(
                &host,
                state.probe_epoch(&host).unwrap(),
                hosts::Discovered::new(id.clone()),
            )
            .unwrap();
        let models = catalog::models(&state, &SystemHardware::default());
        let offer = models
            .iter()
            .find(|model| &model.runtime_model_id == id && !model.installed)
            .unwrap();
        let installed = models
            .iter()
            .find(|model| model.id == model_key(&host.id, id))
            .unwrap();
        assert!(installed.installed);
        assert_ne!(offer.id, installed.id);
    }
}

#[tokio::test]
async fn ollama_offer_and_host_id_share_one_install_lock_and_progress_slot() {
    use crate::local_models::{hosts, install_selected, installer, LocalModelsState};

    let dir = Temp::new();
    let state = std::sync::Arc::new(LocalModelsState::new(dir.0.clone()).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    hosts::save_host_fixture(
        &state,
        LocalHostInput {
            id: Some(hosts::OLLAMA.into()),
            name: "Local Ollama".into(),
            runtime: LocalRuntime::Ollama,
            url: format!("http://{}", listener.local_addr().unwrap()),
            enabled: true,
            api_key: None,
            clear_api_key: None,
            allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
        },
    )
    .unwrap();
    let canonical = "local-ollama/qwen3-coder:30b";
    let offer = "ollama-offer/qwen3-coder:30b";
    let first = install_selected(None, &state, offer, Some(hosts::OLLAMA), None);
    let concurrent = async {
        let (_socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/api/version");
        let error = install_selected(None, &state, canonical, None, None)
            .await
            .unwrap_err();
        assert!(error.contains("already in progress"), "{error}");
        assert_eq!(
            crate::local_models::lock(&state.downloads).keys().collect::<Vec<_>>(),
            vec![canonical],
        );
        installer::cancel(&state, canonical).unwrap();
    };
    let (first, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(first, concurrent)
    })
    .await
    .unwrap();
    assert!(!first.unwrap());
}
