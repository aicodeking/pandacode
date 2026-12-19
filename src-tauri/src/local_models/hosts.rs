use super::{catalog, types::*, LocalModelsState};

use crate::{providers::{LocalModelMeta, ModelInfo}, secret_store, Result};

use reqwest::{Client, RequestBuilder, Response, Url};

use serde::{Deserialize, Serialize};

use serde_json::Value;

use sha2::{Digest, Sha256};

use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::{Duration, Instant},
};

const FILE: &str = "local-models-config.json";

const LABEL: &str = "local model settings";

const SERVICE: &str = "app.pandacode.local-models";

const PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

const MAX_JSON: usize = 4 * 1024 * 1024;

pub(super) const OLLAMA: &str = "local-ollama";

pub(super) const MLX: &str = "local-mlx";

pub(super) fn ollama_can_load(model: &LocalCatalogModel) -> bool {
    model.runtime == LocalRuntime::Ollama && model.host_scope != EndpointScope::External
        && !is_explicit_ollama_cloud_model(&model.runtime_model_id)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Host {
    pub id: String,
    pub name: String,
    pub runtime: LocalRuntime,
    pub url: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network_scope: Option<EndpointScope>,
    #[serde(default)]
    pub endpoint_url_updated_at_ms: Option<i64>,
    #[serde(default)]
    pub allow_unattended_ollama: bool,
    #[serde(default)]
    pub hardware_ram_gb: Option<f64>,
    #[serde(default)]
    pub hardware_bandwidth_gbs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_vram_gb: Option<u32>,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret_ref: Option<String>,
}

impl Host {
    pub fn builtin(&self) -> bool {
        matches!(self.id.as_str(), OLLAMA | MLX)
    }

    pub fn key(&self) -> Option<String> {
        secret_store::get(SERVICE, self.credential_ref()?)
    }

    pub fn endpoint(&self) -> Result<Endpoint> {
        let mut endpoint = validate_endpoint_url(&self.url)?;
        if self.network_scope == Some(EndpointScope::Lan) && endpoint.is_external_name() {
            endpoint.set_scope(EndpointScope::Lan);
        }
        Ok(endpoint)
    }

    pub fn same_config(&self, other: &Self) -> bool {
        self.id == other.id
            && self.enabled == other.enabled
            && self.url == other.url
            && self.runtime == other.runtime
            && self.network_scope == other.network_scope
            && self.allow_unattended_ollama == other.allow_unattended_ollama
            && self.credential_ref() == other.credential_ref()
    }

    fn credential_ref(&self) -> Option<&str> {
        if !self.has_api_key {
            return None;
        }
        match self.secret_ref.as_deref() {
            Some(reference) => reference
                .starts_with(&self.secret_prefix())
                .then_some(reference),
            None => Some(&self.id), // Compatibility with settings saved before secret_ref.
        }
    }

    fn secret_prefix(&self) -> String {
        format!(
            "local-host:{}:{:x}:",
            self.id,
            Sha256::digest(self.url.as_bytes())
        )
    }
}

pub(super) fn builtins() -> [Host; 2] {
    [
        Host {
            id: OLLAMA.into(),
            name: "Local Ollama".into(),
            runtime: LocalRuntime::Ollama,
            url: "http://127.0.0.1:11434".into(),
            enabled: true,
            network_scope: None,
            endpoint_url_updated_at_ms: None,
            allow_unattended_ollama: false,
            hardware_ram_gb: None,
            hardware_bandwidth_gbs: None, hardware_vram_gb: None,
            has_api_key: false,
            secret_ref: None,
        },
        Host {
            id: MLX.into(),
            name: "Local MLX".into(),
            runtime: LocalRuntime::Mlx,
            url: "http://127.0.0.1:8080".into(),
            enabled: true,
            network_scope: None,
            endpoint_url_updated_at_ms: None,
            allow_unattended_ollama: false,
            hardware_ram_gb: None,
            hardware_bandwidth_gbs: None, hardware_vram_gb: None,
            has_api_key: false,
            secret_ref: None,
        },
    ]
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Config {
    pub custom_hosts: Vec<Host>,
    pub builtin_overrides: BTreeMap<String, Host>,
    pub default_model_key: Option<String>,
    pub inventory: BTreeMap<String, Vec<Discovered>>,
    pending_secret_deletions: Vec<String>,
    staged_secret_refs: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    config_epochs: BTreeMap<String, u64>,
    #[serde(skip)]
    inventory_epochs: BTreeMap<String, u64>,
}

impl Config {
    pub fn config_epoch(&self, id: &str) -> u64 {
        self.config_epochs.get(id).copied().unwrap_or_default()
    }

    pub fn probe_epoch(&self, id: &str) -> (u64, u64) {
        (
            self.config_epoch(id),
            self.inventory_epochs.get(id).copied().unwrap_or_default(),
        )
    }

    pub fn change_host(&mut self, id: &str) {
        *self.config_epochs.entry(id.to_owned()).or_default() += 1;
    }

    pub fn change_inventory(&mut self, id: &str) {
        *self.inventory_epochs.entry(id.to_owned()).or_default() += 1;
    }

    pub fn load(dir: &std::path::Path) -> Result<Self> {
        secret_store::load(&dir.join(FILE), LABEL)
    }

    pub fn save(&self, dir: &std::path::Path) -> Result<()> {
        secret_store::update(dir, FILE, LABEL, |_: Self| self.clone())
    }

    pub fn hosts(&self) -> Vec<Host> {
        builtins()
            .into_iter()
            .map(|host| {
                self.builtin_overrides
                    .get(&host.id)
                    .cloned()
                    .unwrap_or(host)
            })
            .chain(self.custom_hosts.iter().cloned())
            .collect()
    }
}

pub(crate) fn list_discovered_provider_models(state: &LocalModelsState) -> Vec<ModelInfo> {
    let hardware = SystemHardware {
        mlx_supported: super::hardware::mlx_supported(),
        ..Default::default()
    };
    let snapshot = state.monitor.published();
    let config = &snapshot.catalog.config;
    let hosts = config.hosts();
    let default = &config.default_model_key;
    let mut models: Vec<_> = catalog::models_for_catalog(state, &snapshot.catalog, &hardware)
        .into_iter()
        .filter(|model| model.installed && (model.host_id != MLX || hardware.mlx_supported))
        .filter(|model| !crate::headless::active() || model.runtime != LocalRuntime::Ollama
            || (model.host_scope != EndpointScope::External
                && !is_explicit_ollama_cloud_model(&model.runtime_model_id)
                && hosts.iter().any(|host| host.id == model.host_id && host.allow_unattended_ollama)))
        .map(|model| {
            let runtime = match model.runtime {
                LocalRuntime::Ollama => "Ollama",
                LocalRuntime::Mlx => "MLX",
                LocalRuntime::Openai => "OpenAI-compatible",
            };
            let scope = match model.host_scope {
                EndpointScope::Loopback => "Local",
                EndpointScope::Lan => "LAN",
                EndpointScope::External => "External",
            };
            let description = if matches!(
                (model.host_id.as_str(), model.host_name.as_str()),
                (OLLAMA, "Local Ollama") | (MLX, "Local MLX")
            ) {
                format!("{runtime} · {scope} · {}", model.description)
            } else {
                format!(
                    "{runtime} · {scope} · {} · {}",
                    model.host_name, model.description
                )
            };
            ModelInfo {
                id: model.model_key,
                name: model.name,
                description,
                reasoning_efforts: vec![],
                default_reasoning_effort: None,
                context_window: (model.context_window > 0).then_some(model.context_window),
                max_output_tokens: None,
                speed_tiers: vec![],
                local: Some(LocalModelMeta {
                    local_runtime: match model.runtime {
                        LocalRuntime::Mlx => "mlx",
                        LocalRuntime::Ollama => "ollama",
                        LocalRuntime::Openai => "openai",
                    }.into(),
                    local_host_name: model.host_name,
                    local_host_scope: match model.host_scope {
                        EndpointScope::Loopback => "loopback",
                        EndpointScope::Lan => "lan",
                        EndpointScope::External => "external",
                    }.into(),
                    local_host_builtin: matches!(model.host_id.as_str(), OLLAMA | MLX),
                }),
                ..ModelInfo::default()
            }
        })
        .collect();
    models.sort_by_key(|model| default.as_ref() != Some(&model.id));
    models
}

mod network;
pub(super) use network::*;
mod client;
pub(super) use client::*;
mod discovery;
pub(super) use discovery::*;
mod ollama;
pub(super) use ollama::*;
mod store;
pub(super) use store::*;
#[cfg(test)]
mod tests;
