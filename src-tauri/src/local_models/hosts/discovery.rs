use super::*;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(in crate::local_models) struct Discovered {
    pub id: String,
    pub bytes: u64,
    pub context: Option<u64>,
    pub family: Option<String>,
    pub params: Option<f64>,
    pub quantization: Option<String>,
    #[serde(default)]
    pub remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host: Option<String>,
    #[serde(default)]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(default)]
    pub wire_tools_rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_artifact: Option<String>,
}

impl Discovered {
    pub fn new(id: String) -> Self {
        Self {
            id,
            bytes: 0,
            context: None,
            family: None,
            params: None,
            quantization: None,
            remote: false,
            remote_host: None,
            tools: None,
            artifact: None,
            wire_tools_rejected: false,
            show_artifact: None,
        }
    }
    pub fn tool_support(&self) -> Option<bool> {
        if self.wire_tools_rejected { Some(false) } else { self.tools }
    }

    pub fn same_artifact(&self, previous: &Self) -> bool {
        self.artifact.as_ref().zip(previous.artifact.as_ref()).is_none_or(|(now, before)| now == before)
            && self.show_artifact.as_ref().zip(previous.show_artifact.as_ref())
                .is_none_or(|(now, before)| now == before)
    }

}

#[derive(Clone, Default)]
pub(in crate::local_models) struct Probe {
    pub inventory_probe_started_at_ms: u64,
    pub inventory_probe_started: Option<Instant>,
    pub last_checked_at_ms: Option<u64>,
    pub result: LocalHostTestResult,
    pub models: Vec<Discovered>,
    pub loaded: Vec<LocalLoadedModel>,
    pub residency_probe_started_at_ms: u64,
    pub residency_probe_started: Option<Instant>,
    pub residency_stale: bool,
}

impl Probe {
    pub fn started(&self) -> (u64, Option<Instant>) {
        (
            self.inventory_probe_started_at_ms,
            self.inventory_probe_started,
        )
    }

    pub fn residency_started(&self) -> (u64, Option<Instant>) {
        (
            self.residency_probe_started_at_ms,
            self.residency_probe_started,
        )
    }

    pub fn set_residency(
        &mut self,
        started: Instant,
        started_ms: u64,
        loaded: Option<Vec<LocalLoadedModel>>,
    ) {
        self.residency_probe_started = Some(started);
        self.residency_probe_started_at_ms = started_ms;
        self.residency_stale = loaded.is_none();
        if let Some(loaded) = loaded {
            self.result.loaded_models = loaded.iter().map(|model| model.name.clone()).collect();
            self.loaded = loaded;
        }
    }

    pub fn copy_residency(&mut self, source: &Self) {
        self.residency_probe_started = source.residency_probe_started;
        self.residency_probe_started_at_ms = source.residency_probe_started_at_ms;
        self.residency_stale = source.residency_stale;
        self.loaded.clone_from(&source.loaded);
        self.result
            .loaded_models
            .clone_from(&source.result.loaded_models);
    }
}

/// Keep the latest successful draft test briefly so Save can publish the same
/// inventory without repeating a network request or keeping the draft credential.
pub(in crate::local_models) struct DraftProbe {
    pub(super) url: String,
    pub(super) runtime: LocalRuntime,
    pub(super) fingerprint: Option<[u8; 32]>,
    pub(super) expires: Instant,
    pub(super) probe: Probe,
    pub(super) source: Option<(String, (u64, u64))>,
}

pub(super) fn fingerprint(key: Option<&str>) -> Option<[u8; 32]> {
    key.map(|key| Sha256::digest(key).into())
}

impl DraftProbe {
    pub(super) fn take_if_matching(
        state: &LocalModelsState,
        host: &Host,
        key: Option<&str>,
        source: Option<(&str, (u64, u64))>,
    ) -> Option<Probe> {
        let mut draft = crate::local_models::lock(&state.draft_probe);
        if !draft.as_ref().is_some_and(|draft| {
            draft.expires > Instant::now()
                && draft.url == host.url
                && draft.runtime == host.runtime
                && draft.fingerprint == fingerprint(key)
                && draft
                    .source
                    .as_ref()
                    .map(|(id, epoch)| (id.as_str(), *epoch))
                    == source
        }) {
            return None;
        }
        let draft = draft.take()?;
        let mut probe = draft.probe;
        for loaded in &mut probe.loaded {
            let (_, id) = loaded.model_id.split_once('/')?;
            loaded.model_id = catalog::model_key(&host.id, id);
            loaded.host_id = host.id.clone();
            loaded.host_name = host.name.clone();
        }
        Some(probe)
    }
}

pub(in crate::local_models) async fn refresh_ollama_loaded(state: &LocalModelsState, revision: &crate::local_models::HostRevision) {
    let host = &revision.host;
    let Some(epoch) = state.probe_epoch(host).filter(|epoch| epoch.0 == revision.epoch) else {
        return;
    };
    let Ok(active) = state.register_host_request(revision) else {
        return;
    };
    let _ = active.cancellable(async {
        let result = tokio::time::timeout(Duration::from_millis(750), async {
            Connection::new(host, revision.key(state)?).await
        })
        .await;
        match result {
            Ok(Ok(conn)) => {
                refresh_ollama_ps(state, host, epoch, &conn).await;
            }
            _ => commit_ollama_loaded(state, host, epoch, Instant::now(), crate::local_models::now_ms(), None),
        }
        Ok(())
    }).await;
}

pub(in crate::local_models) async fn refresh_ollama_ps(
    state: &LocalModelsState,
    host: &Host,
    epoch: (u64, u64),
    conn: &Connection,
) -> Option<Vec<LocalLoadedModel>> {
    if state.probe_epoch(host) != Some(epoch) {
        return None;
    }
    let started = Instant::now();
    let started_ms = crate::local_models::now_ms();
    let mut loaded = tokio::time::timeout(Duration::from_millis(750), conn.json("/api/ps"))
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|response| ollama_loaded(host, conn.scope, &response));
    if let Some(models) = &mut loaded {
        let config = crate::local_models::lock(&state.config);
        restrict_ollama_residency(models, config.inventory.get(&host.id).map_or(&[], Vec::as_slice));
    }
    commit_ollama_loaded(state, host, epoch, started, started_ms, loaded.clone());
    (state.probe_epoch(host) == Some(epoch))
        .then_some(loaded)
        .flatten()
}

pub(in crate::local_models) fn commit_ollama_loaded(
    state: &LocalModelsState,
    host: &Host,
    epoch: (u64, u64),
    started: Instant,
    started_ms: u64,
    loaded: Option<Vec<LocalLoadedModel>>,
) {
    let config = crate::local_models::lock(&state.config);
    if config.probe_epoch(&host.id) != epoch
        || !config
            .hosts()
            .iter()
            .any(|current| current.same_config(host))
    {
        return;
    }
    let mut probes = crate::local_models::lock(&state.probes);
    let probe = probes.entry(host.id.clone()).or_default();
    if probe.residency_started() > (started_ms, Some(started)) {
        return;
    }
    if loaded.is_some() {
        state.clear_recent(&host.id, None);
    }
    probe.set_residency(started, started_ms, loaded);
    drop(probes);
    state.note_checked();
    state.publish_monitor(&config);
}

pub(in crate::local_models) async fn probe_host(host: &Host, key: Option<String>) -> Probe {
    probe_host_with_policy(host, key, false).await
}

pub(super) async fn probe_host_with_policy(host: &Host, key: Option<String>, classify_new_host: bool) -> Probe {
    let start = Instant::now();
    let mut probe = Probe {
        inventory_probe_started_at_ms: crate::local_models::now_ms(),
        inventory_probe_started: Some(start),
        ..Default::default()
    };
    let endpoint = match host.endpoint() {
        Ok(endpoint) => endpoint,
        Err(error) => {
            probe.result.error = Some(error);
            probe.last_checked_at_ms = Some(crate::local_models::now_ms());
            return probe;
        }
    };
    probe.result.scope = endpoint.scope;
    probe.result.warning = endpoint.warning;
    let result = tokio::time::timeout(PROBE_TIMEOUT, async {
        let conn = Connection::connect(host, key, classify_new_host).await?;
        probe.result.scope = conn.scope;
        probe.result.warning.clone_from(&conn.warning);
        match host.runtime {
            LocalRuntime::Ollama => {
                let started = Instant::now();
                let started_ms = crate::local_models::now_ms();
                let probe_optional = |path| {
                    conn.request_json(
                        conn.request(reqwest::Method::GET, path)
                            .timeout(Duration::from_millis(450)),
                    )
                };
                let residency = async {
                    let ps = probe_optional("/api/ps").await;
                    probe.set_residency(
                        started,
                        started_ms,
                        ps.ok().and_then(|ps| ollama_loaded(host, conn.scope, &ps)),
                    );
                };
                let (version, tags, ()) = tokio::join!(
                    probe_optional("/api/version"),
                    conn.json("/api/tags"),
                    residency
                );
                let tags = tags?;
                let list = tags["models"]
                    .as_array()
                    .ok_or("Ollama did not return an installed model list.")?;
                probe.models = list.iter().take(512).filter_map(ollama_tag).collect();
                probe.result.version = version.ok().and_then(|v| clean_text(&v["version"], 64));
                // Keep discovery bounded even if hundreds of models are installed.
                // The selected model is also checked lazily when a turn starts.
                use futures_util::stream::{FuturesUnordered, StreamExt};
                let mut shows = FuturesUnordered::new();
                for model in probe
                    .models
                    .iter()
                    .filter(|model| !is_explicit_ollama_cloud_model(&model.id))
                    .take(8)
                {
                    let request = conn
                        .request(reqwest::Method::POST, "/api/show")
                        .json(&serde_json::json!({"model":model.id}))
                        .timeout(Duration::from_millis(400));
                    let id = model.id.clone();
                    shows.push(async move {
                        let response = send(request).await?;
                        Ok::<_, String>((id, response_json(response).await?))
                    });
                }
                while let Some(result) = shows.next().await {
                    let Ok((id, mut show)) = result else {
                        continue;
                    };
                    if let Some(key) = &conn.key {
                        redact_json(&mut show, key);
                    }
                    if let Some(model) = probe.models.iter_mut().find(|model| model.id == id) {
                        apply_ollama_show(model, &show);
                    }
                }
                restrict_ollama_residency(&mut probe.loaded, &probe.models);
            }
            LocalRuntime::Mlx | LocalRuntime::Openai => {
                let value = conn.json("/v1/models").await?;
                let list = value["data"]
                    .as_array()
                    .ok_or("The endpoint did not return a model list.")?;
                probe.models = list
                    .iter()
                    .take(512)
                    .filter_map(|entry| {
                        let mut model = Discovered::new(clean_text(&entry["id"], 256)?);
                        model.context = entry["context_length"]
                            .as_u64()
                            .or_else(|| entry["max_model_len"].as_u64());
                        Some(model)
                    })
                    .collect();
                probe.result.version = clean_text(&value["version"], 64);
            }
        }
        Ok::<(), String>(())
    })
    .await;
    probe.last_checked_at_ms = Some(crate::local_models::now_ms());
    probe.result.latency_ms = Some(start.elapsed().as_millis() as u64);
    match result {
        Ok(Ok(())) => {
            probe.result.ok = true;
            probe.result.installed_models = probe.models.iter().map(|m| m.id.clone()).collect();
            probe.result.loaded_models = probe.loaded.iter().map(|m| m.name.clone()).collect();
        }
        Ok(Err(error)) => probe.result.error = Some(error),
        Err(_) => probe.result.error = Some("The endpoint check timed out.".into()),
    }
    probe
}

pub(in crate::local_models) fn host_info(state: &LocalModelsState, host: &Host) -> LocalHostInfo {
    let config = crate::local_models::lock(&state.config);
    let probes = crate::local_models::lock(&state.probes);
    host_info_cached(
        &config, host, probes.get(&host.id),
        state.ollama_lifecycle_consented(&host.id, config.config_epoch(&host.id)),
        state.mlx_inventory.count(),
    )
}

pub(in crate::local_models) fn host_info_cached(
    config: &Config,
    host: &Host,
    probe: Option<&Probe>,
    ollama_dispatch_consented: bool,
    installed_mlx_count: usize,
) -> LocalHostInfo {
    let endpoint = host.endpoint().ok();
    let installed = if host.id == MLX { installed_mlx_count } else {
        config.inventory.get(&host.id).map_or(0, Vec::len)
    };
    LocalHostInfo {
        id: host.id.clone(),
        host_revision: config.config_epoch(&host.id),
        name: host.name.clone(),
        runtime: host.runtime,
        url: host.url.clone(),
        enabled: host.enabled,
        builtin: host.builtin(),
        scope: endpoint
            .as_ref()
            .map_or(EndpointScope::default(), |e| e.scope),
        has_api_key: host.has_api_key,
        reachable: host.enabled && probe.is_some_and(|probe| probe.result.ok),
        latency_ms: probe.and_then(|p| p.result.latency_ms),
        last_checked_at_ms: probe.and_then(|p| p.last_checked_at_ms),
        version: probe.and_then(|p| p.result.version.clone()),
        installed_model_count: installed,
        loaded_model_count: probe.map_or(0, |p| p.loaded.len()),
        residency_stale: host.enabled
            && host.runtime == LocalRuntime::Ollama
            && probe.is_none_or(|p| p.residency_stale || p.residency_probe_started.is_none()),
        residency_supported: host.runtime == LocalRuntime::Ollama
            || (host.runtime == LocalRuntime::Mlx && host.builtin()),
        ollama_dispatch_consented: host.enabled && host.runtime == LocalRuntime::Ollama
            && ollama_dispatch_consented,
        allow_unattended_ollama: host.allow_unattended_ollama,
        hardware_ram_gb: host.hardware_ram_gb,
        hardware_bandwidth_gbs: host.hardware_bandwidth_gbs,
        hardware_vram_gb: host.hardware_vram_gb,
        last_error: probe.and_then(|p| p.result.error.clone()),
        warning: endpoint.and_then(|e| e.warning),
    }
}
