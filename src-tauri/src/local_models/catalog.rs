use super::{hardware::evaluate_compatibility, hosts, installer, types::*, LocalModelsState};

use crate::{secret_store, Result};

use futures_util::{stream, StreamExt};

use serde::{Deserialize, Serialize};

use std::{collections::BTreeMap, sync::OnceLock, time::Duration};

const OVERLAY: &str = "local-models-catalog.json";

const LABEL: &str = "local model catalog";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    runtime: LocalCatalogRuntime,
    runtime_model_id: String,
    name: String,
    family: String,
    description: String,
    params_billions: f64,
    active_params_billions: Option<f64>,
    quantization: String,
    download_bytes: u64,
    ram_required_bytes: u64,
    context_window: u64,
    popularity_rank: u32,
    trending_score: f64,
    tags: Vec<String>,
    license: String,
}

pub(super) struct Entry {
    pub runtime: LocalCatalogRuntime,
    pub model: LocalCatalogModel,
}

impl Entry {
    pub fn builtin_host(&self) -> &'static str {
        match self.runtime {
            LocalCatalogRuntime::Mlx => hosts::MLX,
            LocalCatalogRuntime::Ollama => hosts::OLLAMA,
        }
    }
}

fn unknown_compatibility() -> ModelCompatibility {
    ModelCompatibility {
        tier: CompatibilityTier::Good,
        label: String::new(),
        reason: String::new(),
        required_memory_bytes: 0,
        estimated_tok_per_sec: None,
        fits_in_gpu: false,
    }
}

pub(super) fn curated() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let rows: Vec<Row> = serde_json::from_str(include_str!("catalog.json"))
            .expect("embedded local model catalog must be valid");
        rows.into_iter()
            .map(|row| {
                let supports_tools = if matches!(row.family.as_str(), "Gemma 3" | "Phi-4")
                    || row.tags.iter().any(|tag| tag == "chat-only")
                {
                    Some(false)
                } else if row.tags.iter().any(|tag| tag == "agentic") {
                    Some(true)
                } else {
                    None
                };
                let mut entry = Entry {
                    runtime: row.runtime,
                    model: LocalCatalogModel {
                        id: String::new(),
                        model_key: String::new(),
                        runtime: row.runtime.into(),
                        runtime_model_id: row.runtime_model_id,
                        name: row.name,
                        family: row.family,
                        host_id: String::new(),
                        host_name: String::new(),
                        host_scope: EndpointScope::Loopback,
                        description: row.description,
                        params_billions: row.params_billions,
                        active_params_billions: row.active_params_billions,
                        quantization: row.quantization,
                        download_bytes: row.download_bytes,
                        ram_required_bytes: row.ram_required_bytes,
                        context_window: row.context_window,
                        supports_tools,
                        popularity_rank: row.popularity_rank,
                        trending_score: row.trending_score,
                        downloads_count: None,
                        tags: row.tags,
                        license: row.license,
                        installed: false,
                        verification_state: None,
                        loaded: false,
                        loaded_memory_bytes: None,
                        custom_installed: false,
                        compatibility: unknown_compatibility(),
                        local_compatibility: unknown_compatibility(),
                    },
                };
                entry.model.host_id = entry.builtin_host().into();
                entry.model.id = model_key(entry.builtin_host(), &entry.model.runtime_model_id);
                entry.model.model_key = entry.model.id.clone();
                entry
            })
            .collect()
    })
}

pub(super) fn model_key(host: &str, runtime_id: &str) -> String {
    format!("{host}/{runtime_id}")
}

pub(super) fn ollama_runtime_id(id: &str) -> &str {
    id.strip_suffix(":latest")
        .filter(|bare| curated().iter().any(|entry| {
            entry.runtime == LocalCatalogRuntime::Ollama && entry.model.runtime_model_id == *bare
        }))
        .unwrap_or(id)
}

pub(super) fn matching(runtime: LocalRuntime, id: &str) -> Option<&'static Entry> {
    let id = if runtime == LocalRuntime::Ollama { ollama_runtime_id(id) } else { id };
    curated()
        .iter()
        .find(|entry| entry.model.runtime == runtime && entry.model.runtime_model_id == id)
}

#[cfg(test)]
#[test]
fn tool_support_distinguishes_explicitly_unsupported_from_unknown() {
    for id in ["gemma3:27b", "phi4:14b"] {
        let model = &matching(LocalRuntime::Ollama, id).unwrap().model;
        assert_eq!(model.supports_tools, Some(false));
        assert_eq!(serde_json::to_value(model).unwrap()["supportsTools"], false);
    }
    let mut found = hosts::Discovered::new("unknown".into());
    let mut model = local_model(&found, LocalRuntime::Ollama);
    assert_eq!(model.supports_tools, None);
    hosts::apply_ollama_show(
        &mut found,
        &serde_json::json!({"capabilities":["completion"]}),
    );
    apply_discovered(&mut model, &found);
    assert_eq!(model.supports_tools, Some(false));
    hosts::apply_ollama_show(
        &mut found,
        &serde_json::json!({"capabilities":["completion", "tools"]}),
    );
    apply_discovered(&mut model, &found);
    assert_eq!(model.supports_tools, Some(true));
}

fn apply_discovered(model: &mut LocalCatalogModel, found: &hosts::Discovered) {
    if let Some(context) = found.context {
        model.context_window = context;
    }
    let explicit_cloud =
        model.runtime == LocalRuntime::Ollama && hosts::is_explicit_ollama_cloud_model(&found.id);
    model.supports_tools = if explicit_cloud && !found.wire_tools_rejected {
        None
    } else {
        found.tool_support().or(model.supports_tools)
    };
    if model.supports_tools == Some(false) {
        model.tags.retain(|tag| tag != "agentic");
        if !model.tags.iter().any(|tag| tag == "chat-only") {
            model.tags.push("chat-only".into());
        }
    } else if model.supports_tools == Some(true) {
        model.tags.retain(|tag| tag != "chat-only");
        if !model.tags.iter().any(|tag| tag == "agentic") {
            model.tags.push("agentic".into());
        }
    }
    if (found.remote || explicit_cloud) && model.runtime == LocalRuntime::Ollama {
        model.host_scope = EndpointScope::External;
        model.tags.push("ollama-cloud".into());
        model.description = format!("Ollama Cloud. {}", model.description);
    }
}

#[test]
fn bundled_recency_and_popularity_rank_different_models() {
    let mut popular: Vec<_> = curated().iter().map(|entry| &entry.model).collect();
    let mut trending = popular.clone();
    popular.sort_by_key(|model| model.popularity_rank);
    trending.sort_by(|a, b| b.trending_score.total_cmp(&a.trending_score));
    let ids = |models: Vec<&LocalCatalogModel>| {
        models.into_iter().take(12).map(|model| model.runtime_model_id.clone()).collect::<Vec<_>>()
    };
    assert_ne!(ids(popular.clone()), ids(trending.clone()));
    assert!(popular[..12].iter().any(|model| model.trending_score >= 75.0));
    assert!(popular[..12].iter().any(|model| {
        model.runtime_model_id.to_ascii_lowercase().contains("qwen2.5-coder") && model.trending_score < 75.0
    }));
    assert!(trending[..12].iter().all(|model| model.trending_score >= 80.0));
}

#[cfg(test)]
pub(super) fn models(
    state: &LocalModelsState,
    hardware: &SystemHardware,
) -> Vec<LocalCatalogModel> {
    let published = state.monitor.published();
    let catalog = &published.catalog;
    models_for_catalog(state, catalog, hardware)
}

pub(super) fn models_for_catalog(
    state: &LocalModelsState,
    catalog: &super::MonitorCatalog,
    hardware: &SystemHardware,
) -> Vec<LocalCatalogModel> {
    let config = &catalog.config;
    let mlx = state.mlx_inventory.models.load();
    let overlay = state.overlay.load();
    let now = crate::storage::now();
    let ranks = live_ranks(&overlay);
    let trending_max = live_trending_max(&overlay, now);
    let loaded = state.resident_models(catalog);
    let reachable_ollama = catalog.hosts.iter()
        .filter(|host| {
            host.enabled && host.reachable
                && host.runtime == LocalRuntime::Ollama && host.scope != EndpointScope::External
        })
        .min_by_key(|host| host.id != hosts::OLLAMA);
    let mut models = Vec::new();
    for host in config
        .hosts()
        .into_iter()
        .filter(|h| h.enabled || h.builtin())
    {
        let Ok(endpoint) = host.endpoint() else {
            continue;
        };
        let inventory = config
            .inventory
            .get(&host.id)
            .filter(|_| host.enabled)
            .map_or(&[][..], Vec::as_slice);
        let builtins = curated().iter().filter(|entry| host.id == entry.builtin_host())
            .map(|entry| entry.model.clone());
        let community = overlay.stats.values().filter(|_| host.id == hosts::MLX)
            .filter_map(|stat| dynamic_model(stat, stat.offer.as_ref()?));
        for mut model in builtins.chain(community) {
            bind_host(&mut model, &host, endpoint.scope);
            if host.id == hosts::OLLAMA {
                if let Some(chosen) = reachable_ollama {
                    model.host_id.clone_from(&chosen.id);
                    model.host_name.clone_from(&chosen.name);
                    model.host_scope = chosen.scope;
                    model.model_key = model_key(&chosen.id, &model.runtime_model_id);
                }
                model.id = format!("ollama-offer/{}", model.runtime_model_id);
            } else {
                if let Some(found) = inventory.iter().find(|i| i.id == model.runtime_model_id) {
                    model.installed = true;
                    apply_discovered(&mut model, found);
                }
                if host.enabled && host.id == hosts::MLX {
                    let installation = mlx.get(&model.runtime_model_id);
                    model.installed = installation.is_some();
                    model.verification_state = installation.map(MlxInstallation::verification_state);
                }
            }
            apply_hub_stat(&mut model, &overlay, &ranks, now, trending_max);
            let limits = reachable_ollama.filter(|chosen| chosen.id == model.host_id)
                .map_or((host.hardware_ram_gb, host.hardware_bandwidth_gbs, host.hardware_vram_gb),
                    |chosen| (chosen.hardware_ram_gb, chosen.hardware_bandwidth_gbs, chosen.hardware_vram_gb));
            add_load_details(&mut model, &loaded, hardware, limits);
            models.push(model);
        }
        let imported = mlx.keys().filter(|_| host.id == hosts::MLX && host.enabled)
            .map(|id| hosts::Discovered::new(id.clone()));
        for discovered in inventory.iter().cloned().chain(imported) {
            let key = model_key(&host.id, &discovered.id);
            if models.iter().any(|model| model.id == key) {
                continue;
            }
            let mut model = if let Some(entry) = matching(host.runtime, &discovered.id) {
                entry.model.clone()
            } else {
                local_model(&discovered, host.runtime)
            };
            bind_host(&mut model, &host, endpoint.scope);
            if host.id == hosts::MLX {
                let Some(installation) = mlx.get(&model.runtime_model_id) else {
                    continue;
                };
                model.verification_state = Some(installation.verification_state());
            }
            model.installed = true;
            apply_discovered(&mut model, &discovered);
            apply_hub_stat(&mut model, &overlay, &ranks, now, trending_max);
            add_load_details(&mut model, &loaded, hardware, (host.hardware_ram_gb, host.hardware_bandwidth_gbs, host.hardware_vram_gb));
            models.push(model);
        }
    }
    models
}

// Keep direct install lookups working without listing an uninstalled row for each LAN host.
pub(super) fn ollama_package_for_host(
    host: &hosts::Host,
    id: &str,
    hardware: &SystemHardware,
) -> Option<LocalCatalogModel> {
    if host.runtime != LocalRuntime::Ollama {
        return None;
    }
    let scope = host.endpoint().ok()?.scope;
    let mut model = matching(host.runtime, id)?.model.clone();
    bind_host(&mut model, host, scope);
    add_load_details(&mut model, &[], hardware, (host.hardware_ram_gb, host.hardware_bandwidth_gbs, host.hardware_vram_gb));
    Some(model)
}

fn bind_host(model: &mut LocalCatalogModel, host: &hosts::Host, scope: EndpointScope) {
    model.host_id = host.id.clone();
    model.host_name = host.name.clone();
    model.host_scope = scope;
    model.id = model_key(&host.id, &model.runtime_model_id);
    model.model_key = model.id.clone();
}

fn add_load_details(
    model: &mut LocalCatalogModel,
    loaded: &[LocalLoadedModel],
    hardware: &SystemHardware,
    (ram, bandwidth, vram): (Option<f64>, Option<f64>, Option<u32>),
) {
    let running = loaded.iter().find(|entry| entry.model_id == model.id);
    model.loaded = running.is_some();
    model.loaded_memory_bytes = running.map(|entry| entry.memory_bytes);
    model.local_compatibility = evaluate_compatibility(model, hardware, EndpointScope::Loopback);
    model.compatibility = match model.host_scope {
        EndpointScope::Loopback => model.local_compatibility.clone(),
        EndpointScope::Lan => super::hardware::evaluate_lan(model, ram, bandwidth, vram),
        EndpointScope::External => evaluate_compatibility(model, hardware, model.host_scope),
    };
}

fn local_model(found: &hosts::Discovered, runtime: LocalRuntime) -> LocalCatalogModel {
    LocalCatalogModel {
        id: String::new(),
        model_key: String::new(),
        host_id: String::new(),
        host_name: String::new(),
        host_scope: EndpointScope::Loopback,
        family: found.family.clone().unwrap_or_else(|| "Discovered".into()),
        name: found.id.clone(),
        runtime,
        runtime_model_id: found.id.clone(),
        description: "Discovered on this endpoint.".into(),
        params_billions: found.params.unwrap_or(0.0),
        active_params_billions: None,
        quantization: found.quantization.clone().unwrap_or_default(),
        download_bytes: found.bytes,
        ram_required_bytes: found.bytes.saturating_add(found.bytes / 5),
        context_window: found.context.unwrap_or(0),
        supports_tools: found.tool_support(),
        popularity_rank: u32::MAX,
        trending_score: 0.0,
        downloads_count: None,
        tags: Vec::new(),
        license: String::new(),
        installed: true,
        verification_state: None,
        loaded: false,
        loaded_memory_bytes: None,
        custom_installed: true,
        compatibility: unknown_compatibility(),
        local_compatibility: unknown_compatibility(),
    }
}

#[test]
fn current_coding_packages_are_vetted_and_default_ollama_tags_share_an_offer() {
    for (runtime, id, total, active, context) in [
        (LocalRuntime::Mlx, "mlx-community/Qwen3-Coder-Next-4bit", 80.0, 3.0, 262144),
        (LocalRuntime::Ollama, "qwen3-coder-next", 80.0, 3.0, 262144),
        (LocalRuntime::Mlx, "mlx-community/Devstral-Small-2-24B-Instruct-2512-4bit", 24.0, 24.0, 262144),
        (LocalRuntime::Ollama, "devstral-small-2", 24.0, 24.0, 393216),
    ] {
        let model = &matching(runtime, id).unwrap().model;
        assert_eq!(model.params_billions, total);
        assert_eq!(model.active_params_billions, Some(active));
        assert_eq!(model.context_window, context);
        assert_eq!(model.supports_tools, Some(true));
        assert!(model.ram_required_bytes > model.download_bytes);
        assert!(model.popularity_rank <= 4);
        if runtime == LocalRuntime::Ollama {
            let tag = hosts::ollama_tag(&serde_json::json!({"model":format!("{id}:latest")})).unwrap();
            assert_eq!(tag.id, id);
            assert_eq!(matching(runtime, &format!("{id}:latest")).unwrap().model.id, model.id);
        }
    }
}

mod remote;
pub(super) use remote::*;
mod inventory;
pub(super) use inventory::*;
