use super::*;

impl LocalModelsState {
    pub(super) fn record_probe(
        &self,
        host: &hosts::Host,
        start_epoch: (u64, u64),
        mut probe: hosts::Probe,
    ) -> Result<bool> {
        let _write = lock(&self.config_write);
        let mut config = lock(&self.config);
        if config.probe_epoch(&host.id) != start_epoch
            || !config
                .hosts()
                .iter()
                .any(|current| current.same_config(host))
        {
            return Ok(false);
        }
        if host.runtime == LocalRuntime::Ollama && !probe.result.ok {
            if let Some(started) = probe.inventory_probe_started {
                if probe.residency_probe_started.is_none() {
                    probe.set_residency(started, probe.inventory_probe_started_at_ms, None);
                }
            }
        }
        let mut probes = lock(&self.probes);
        let previous = probes.get_mut(&host.id);
        if let Some(previous) = previous.filter(|previous| probe.started() < previous.started()) {
            if probe.residency_started() > previous.residency_started() {
                if probe.residency_stale {
                    probe.loaded.clone_from(&previous.loaded);
                    probe
                        .result
                        .loaded_models
                        .clone_from(&previous.result.loaded_models);
                } else {
                    self.clear_recent(&host.id, None);
                }
                previous.copy_residency(&probe);
                drop(probes);
                self.publish_monitor(&config);
            }
            return Ok(false);
        }
        if let Some(cached) = config.inventory.get(&host.id) {
            for model in &mut probe.models {
                if let Some(previous) = cached.iter().find(|previous| previous.id == model.id) {
                    if model.same_artifact(previous) {
                        model.artifact = model.artifact.take().or_else(|| previous.artifact.clone());
                        model.wire_tools_rejected |= previous.wire_tools_rejected;
                        model.show_artifact = model.show_artifact.take().or_else(|| previous.show_artifact.clone());
                        if host.runtime != LocalRuntime::Ollama
                            || !hosts::is_explicit_ollama_cloud_model(&model.id)
                        {
                            model.tools = model.tools.or(previous.tools);
                        }
                    }
                    model.context = model.context.or(previous.context);
                    model.remote |= previous.remote;
                    if model.remote_host.is_none() {
                        model.remote_host.clone_from(&previous.remote_host);
                    }
                }
            }
        }
        if probe.result.ok && config.inventory.get(&host.id) != Some(&probe.models) {
            let mut next = config.clone();
            next.inventory.insert(host.id.clone(), probe.models.clone());
            drop(probes);
            config = self.persist_config(config, next)?;
            probes = lock(&self.probes);
        }
        let previous = probes.get(&host.id);
        if let Some(previous) = previous {
            if previous.residency_started() > probe.residency_started() {
                probe.copy_residency(previous);
            } else if probe.residency_stale {
                probe.loaded.clone_from(&previous.loaded);
                probe
                    .result
                    .loaded_models
                    .clone_from(&previous.result.loaded_models);
            }
        }
        if !probe.residency_stale
            && probe.residency_probe_started.is_some()
            && previous
                .is_none_or(|previous| previous.residency_started() <= probe.residency_started())
        {
            self.clear_recent(&host.id, None);
        }
        probes.insert(host.id.clone(), probe);
        drop(probes);
        self.note_checked();
        self.publish_monitor(&config);
        Ok(true)
    }

    pub(super) fn note_installed(&self, revision: &HostRevision, model: &LocalCatalogModel) -> Result<()> {
        let host = &revision.host;
        let _write = lock(&self.config_write);
        let mut config = lock(&self.config);
        if !revision.matches(&config) {
            return Err("The model host changed before the installation could be recorded.".into());
        }
        let mut next = config.clone();
        next.change_inventory(&host.id);
        let inventory = next.inventory.entry(host.id.clone()).or_default();
        if inventory.iter().any(|found| found.id == model.runtime_model_id) {
            *config = next;
        } else {
            inventory.push(hosts::Discovered::new(model.runtime_model_id.clone()));
            let config = self.persist_config(config, next)?;
            self.publish_monitor(&config);
        }
        Ok(())
    }

    pub(super) fn reconcile_ollama_install(
        &self,
        revision: &HostRevision,
        model: &LocalCatalogModel,
        epoch: (u64, u64),
        found: Option<hosts::Discovered>,
    ) -> Result<bool> {
        let host_id = &revision.host.id;
        let _write = lock(&self.config_write);
        let mut config = lock(&self.config);
        if !revision.matches(&config) || config.probe_epoch(host_id) != epoch {
            return Err("The host inventory changed while checking the interrupted pull.".into());
        }
        let mut next = config.clone();
        if let Some(found) = found {
            let inventory = next.inventory.entry(host_id.clone()).or_default();
            // Preserve capabilities for the same artifact, but invalidate them on replacement.
            match inventory.iter_mut().find(|entry| entry.id == found.id) {
                Some(previous) if !found.same_artifact(previous) => *previous = found,
                Some(previous) if previous.artifact.is_none() => previous.artifact = found.artifact,
                Some(_) => (),
                None => inventory.push(found),
            }
        } else if let Some(inventory) = next.inventory.get_mut(host_id) {
            inventory.retain(|entry| entry.id != model.runtime_model_id);
        }
        next.change_inventory(host_id);
        let changed = next.inventory != config.inventory;
        if changed {
            config = self.persist_config(config, next)?;
        } else {
            *config = next;
        }
        self.publish_monitor(&config);
        Ok(changed)
    }

    pub(super) fn note_removed(&self, revision: &HostRevision, model: &LocalCatalogModel) -> Result<()> {
        let host = &revision.host;
        let _write = lock(&self.config_write);
        let mut config = lock(&self.config);
        if !revision.matches(&config) {
            return Err("The model host changed before the removal could be recorded.".into());
        }
        let mut next = config.clone();
        if let Some(list) = next.inventory.get_mut(&host.id) {
            list.retain(|found| found.id != model.runtime_model_id);
        }
        if next.default_model_key.as_deref() == Some(&model.model_key) {
            next.default_model_key = None;
        }
        if next != *config {
            next.change_inventory(&host.id);
            config = self.persist_config(config, next)?;
        } else {
            config.change_inventory(&host.id);
        }
        if let Some(probe) = lock(&self.probes).get_mut(&host.id) {
            probe.loaded.retain(|loaded| loaded.model_id != model.id);
        }
        self.clear_recent(&host.id, Some(&model.id));
        self.publish_monitor(&config);
        Ok(())
    }

    pub(super) async fn refresh_mlx_inventory(&self) -> bool {
        let dir = self.dir.clone();
        let inventory = self.mlx_inventory.clone();
        let overlay = self.overlay.load();
        let changed = match crate::blocking(move || Ok(inventory.refresh(&dir, &overlay))).await {
            Ok(changed) => changed,
            Err(error) => {
                eprintln!("Could not refresh the MLX inventory: {error}");
                return false;
            }
        };
        if changed {
            self.publish_monitor(&lock(&self.config));
        }
        changed
    }

    pub(super) fn discovery_hosts(&self, probe_lan: bool, probe_host_id: Option<&str>) -> Vec<hosts::Host> {
        let target = if probe_lan { None } else { probe_host_id };
        self.monitor.published().catalog.config.hosts().into_iter()
            .filter(|host| {
                host.enabled && !(host.id == hosts::MLX && self.mlx.running())
                    && host.endpoint().is_ok_and(|endpoint| {
                        target.map_or_else(|| discovery_scope(endpoint.scope, probe_lan), |id| host.id == id)
                    })
            })
            .collect()
    }

    pub(super) async fn discovery_probe(
        self: &Arc<Self>,
        host: &hosts::Host,
        epoch: u64,
    ) -> Result<hosts::Probe> {
        let revision = HostRevision { host: host.clone(), epoch };
        let active = self.register_host_request(&revision)?;
        let state = self.clone();
        let checked_host = host.clone();
        let key = crate::blocking(move || state.key_for_host(&checked_host)).await?;
        active.cancellable(async { Ok(hosts::probe_host(host, key).await) }).await
    }

    /// Explicit refresh runs independently of overview reads.
    pub(super) async fn refresh_discovery(
        self: &Arc<Self>,
        app: &AppHandle,
        probe_lan: bool,
        probe_host_id: Option<&str>,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<usize> {
        self.mlx.refresh_status();
        let hosts_to_probe = || self.discovery_hosts(probe_lan, probe_host_id);
        let _refresh = match deadline {
            Some(deadline) => {
                match tokio::time::timeout_at(deadline, self.discovery.lock()).await {
                    Ok(lock) => lock,
                    Err(_) => return Ok(hosts_to_probe().len()),
                }
            }
            None => self.discovery.lock().await,
        };
        if self.stopped.is_cancelled() {
            return Ok(0);
        }
        if hardware::mlx_supported() {
            let state = self.clone();
            let app = app.clone();
            tokio::spawn(async move {
                if state.refresh_mlx_inventory().await {
                    changed(&app, "inventory");
                }
                let available = mlx_runtime::installed().await;
                if state.mlx_available.swap(available, Ordering::AcqRel) != available {
                    changed(&app, "runtime");
                }
            });
        }
        let mut probes = tokio::task::JoinSet::new();
        for host in hosts_to_probe() {
            let state = self.clone();
            probes.spawn(async move {
                let started = Instant::now();
                let started_ms = now_ms();
                let start_epoch = state.probe_epoch(&host)?;
                let (epoch, _) = start_epoch;
                let result = tokio::time::timeout(
                    Duration::from_millis(1500),
                    state.discovery_probe(&host, epoch),
                )
                .await;
                Some((host, start_epoch, started, started_ms, result))
            });
        }
        let mut timed_out = 0;
        while !probes.is_empty() {
            let joined = match deadline {
                Some(deadline) => match tokio::time::timeout_at(deadline, probes.join_next()).await
                {
                    Ok(result) => result,
                    Err(_) => return Ok(timed_out + probes.len()),
                },
                None => probes.join_next().await,
            };
            let Some(Ok(Some((host, start_epoch, started, started_ms, result)))) = joined else {
                continue;
            };
            if host.id == hosts::MLX && self.mlx.running() {
                continue;
            }
            timed_out += usize::from(result.is_err());
            let mut probe = result
                .map_err(|_| "The endpoint check timed out.".to_owned())
                .and_then(|result| result)
                .unwrap_or_else(|error| hosts::Probe {
                    result: LocalHostTestResult {
                        error: Some(error),
                        ..Default::default()
                    },
                    last_checked_at_ms: Some(now_ms()),
                    ..Default::default()
                });
            probe.inventory_probe_started = Some(started);
            probe.inventory_probe_started_at_ms = started_ms;
            let state = self.clone();
            if crate::blocking(move || state.record_probe(&host, start_epoch, probe)).await? {
                changed(app, "hostTested");
            }
        }
        Ok(timed_out)
    }
}

#[test]
fn discovery_persistence_failure_leaves_the_published_inventory_intact() {
    let directory = super::tests::Temp::new();
    let state = LocalModelsState::new(directory.0.clone()).unwrap();
    let host = state.host(hosts::OLLAMA).unwrap();
    let config_path = directory.0.join("local-models-config.json");
    if config_path.is_file() {
        std::fs::remove_file(&config_path).unwrap();
    }
    std::fs::create_dir(&config_path).unwrap();
    let epoch = state.probe_epoch(&host).unwrap();
    let probe = hosts::Probe {
        result: LocalHostTestResult { ok: true, ..Default::default() },
        models: vec![hosts::Discovered::new("fixture".into())],
        ..Default::default()
    };
    let error = state.record_probe(&host, epoch, probe.clone()).unwrap_err();
    assert!(error.contains("Could not save Local Models settings"), "{error}");
    assert!(state.discovered_model(&host, "fixture").is_none());
    std::fs::remove_dir(&config_path).unwrap();
    assert!(state.record_probe(&host, epoch, probe).unwrap());
    assert!(state.discovered_model(&host, "fixture").is_some());
}
