use super::*;

impl LocalModelsState {
    pub(super) fn publish_telemetry(&self, session: &str, telemetry: LocalInferenceTelemetry) {
        let mut runs = lock(&self.telemetry);
        runs.active.insert(session.to_owned(), telemetry);
        runs.order
            .insert(session.to_owned(), std::time::Instant::now());
        self.publish_inference_view(&mut runs);
    }

    pub(super) fn start_telemetry(
        &self,
        session: &str,
        telemetry: LocalInferenceTelemetry,
        epoch: u64,
    ) -> Arc<StreamTelemetry> {
        let mut runs = lock(&self.telemetry);
        let stream = Arc::new(StreamTelemetry::default());
        runs.host_epochs.insert(session.to_owned(), epoch);
        runs.streams.insert(session.to_owned(), stream.clone());
        runs.active.insert(session.to_owned(), telemetry);
        runs.order.insert(session.to_owned(), Instant::now());
        self.publish_inference_view(&mut runs);
        stream
    }

    pub(super) fn publish_inference_view(&self, runs: &mut InferenceRuns) {
        runs.recent_resident
            .retain(|_, (completed, _, _)| completed.elapsed() < RESIDENCY_HANDOFF_TTL);
        let selected = runs
            .active
            .iter()
            .max_by_key(|(session, run)| {
                (
                    run.status == LocalMonitorStatus::Generating,
                    runs.order.get(session.as_str()),
                )
            });
        let telemetry = selected.map_or(&runs.last_completed, |(_, run)| run).clone();
        let stream = selected
            .and_then(|(session, _)| runs.streams.get(session))
            .cloned();
        let active = runs.active.iter().filter_map(|(session, run)| {
            if run.runtime == Some(LocalRuntime::Mlx) && run.can_unload {
                return None;
            }
            optimistic_resident(run).zip(runs.host_epochs.get(session).copied())
        }).collect();
        self.inference_view.replace(InferenceView {
            telemetry,
            stream,
            active,
            recent: runs.recent_resident.values().cloned().collect(),
        });
    }

    pub(super) fn displayed_telemetry(&self) -> LocalInferenceTelemetry {
        let view = self.inference_view.load();
        let mut telemetry = view.telemetry.clone();
        if let Some(stream) = &view.stream {
            stream.apply(&mut telemetry);
        }
        telemetry.stalled = telemetry.status == LocalMonitorStatus::Generating
            && telemetry.generated_tokens > 0
            && telemetry
                .last_token_at_ms
                .is_some_and(|last_token| now_ms().saturating_sub(last_token) > 2500);
        if telemetry.stalled {
            telemetry.tokens_per_sec = 0.0;
        }
        telemetry
    }

    pub(super) fn finish_telemetry(
        &self,
        session: &str,
        outcome: RunOutcome,
        original_host: Option<&HostRevision>,
    ) -> Option<HostRevision> {
        let config = lock(&self.config);
        let mut runs = lock(&self.telemetry);
        let mut run = runs.active.remove(session)?;
        runs.order.remove(session);
        if let Some(stream) = runs.streams.remove(session) {
            stream.apply(&mut run);
        }
        let host_epoch = runs.host_epochs.remove(session);
        let host = run
            .model_key
            .as_deref()
            .and_then(|key| key.split_once('/'))
            .map(|(host, _)| host)
            .filter(|host| {
                host_epoch == Some(config.config_epoch(host))
                    && config
                        .hosts()
                        .iter()
                        .any(|current| current.enabled && current.id == *host)
            });
        // The managed MLX child is already the source of truth for its residency.
        if outcome == RunOutcome::Completed
            && run.generated_tokens > 0
            && (run.runtime != Some(LocalRuntime::Mlx) || !run.can_unload)
        {
            if let Some((model, epoch)) =
                host.and_then(|_| optimistic_resident(&run)).zip(host_epoch)
            {
                runs.recent_resident
                    .insert(model.model_id.clone(), (Instant::now(), model, epoch));
            }
        }
        run.status = if outcome == RunOutcome::Failed {
            LocalMonitorStatus::Error
        } else {
            LocalMonitorStatus::Idle
        };
        if outcome != RunOutcome::Completed {
            run.tokens_per_sec = 0.0;
        }
        run.stalled = false;
        run.updated_at_ms = crate::storage::now();
        let refresh = original_host.filter(|revision| {
            run.runtime == Some(LocalRuntime::Ollama)
                && host == Some(revision.host.id.as_str())
                && revision.matches(&config)
        }).cloned();
        runs.last_completed = run;
        self.publish_inference_view(&mut runs);
        drop(runs);
        drop(config);
        self.monitor.inference_finished();
        refresh
    }

    #[cfg(test)]
    pub(super) fn loaded_models(&self) -> Vec<LocalLoadedModel> {
        self.resident_models(&self.monitor.published().catalog)
    }

    pub(super) fn resident_models(&self, catalog: &MonitorCatalog) -> Vec<LocalLoadedModel> {
        let mut loaded = catalog.loaded.clone();
        if catalog.epochs.contains_key(hosts::MLX) {
            loaded.extend(self.mlx.loaded());
        }
        self.merge_residency(loaded, |id| catalog.epochs.get(id).copied())
    }

    pub(super) fn merge_residency(
        &self,
        mut loaded: Vec<LocalLoadedModel>,
        epoch: impl Fn(&str) -> Option<u64>,
    ) -> Vec<LocalLoadedModel> {
        let now = crate::storage::now();
        loaded.retain(|model| {
            epoch(&model.host_id).is_some()
                && model.expires_at_ms.is_none_or(|expires| expires > now)
        });
        let view = self.inference_view.load();
        let recent = view.recent.iter()
            .filter(|(completed, _, _)| completed.elapsed() < RESIDENCY_HANDOFF_TTL)
            .map(|(_, model, epoch)| (model, epoch));
        for (model, loaded_epoch) in view.active.iter().map(|(model, epoch)| (model, epoch)).chain(recent) {
            if epoch(&model.host_id) == Some(*loaded_epoch)
                && !loaded.iter().any(|entry| entry.model_id == model.model_id)
            {
                loaded.push(model.clone());
            }
        }
        loaded.sort_by(|a, b| a.model_id.cmp(&b.model_id));
        loaded
    }

    pub(super) fn clear_recent(&self, host: &str, model: Option<&str>) {
        let mut runs = lock(&self.telemetry);
        runs.recent_resident.retain(|id, (_, resident, _)| {
            resident.host_id != host || model.is_some_and(|model| id != model)
        });
        self.publish_inference_view(&mut runs);
    }

    pub(super) fn preserve_host_residency(&self, host: &str, previous: u64, current: u64) {
        let mut runs = lock(&self.telemetry);
        let InferenceRuns { active, host_epochs, recent_resident, .. } = &mut *runs;
        for (session, run) in active {
            let model_host = run.model_key.as_deref().and_then(|key| key.split_once('/'));
            if model_host.is_some_and(|(id, _)| id == host) {
                if let Some(epoch) = host_epochs.get_mut(session).filter(|epoch| **epoch == previous) {
                    *epoch = current;
                }
            }
        }
        for (_, model, epoch) in recent_resident.values_mut() {
            if model.host_id == host && *epoch == previous {
                *epoch = current;
            }
        }
        self.publish_inference_view(&mut runs);
    }

    pub(super) fn note_checked(&self) {
        self.last_checked_at_ms
            .fetch_max(now_ms(), Ordering::Relaxed);
    }

    pub(super) fn note_load_changed(&self, revision: &HostRevision, model: &LocalCatalogModel, load: bool) -> bool {
        let host = &revision.host;
        let _write = lock(&self.config_write);
        let mut config = lock(&self.config);
        if !revision.matches(&config) {
            return false;
        }
        config.change_inventory(&host.id);
        if !load {
            if let Some(probe) = lock(&self.probes).get_mut(&host.id) {
                probe.loaded.retain(|entry| entry.model_id != model.id);
            }
            self.clear_recent(&host.id, Some(&model.id));
        }
        self.publish_monitor(&config);
        true
    }

    pub(super) async fn record_load_change(
        self: &Arc<Self>, revision: &HostRevision, model: &LocalCatalogModel, load: bool,
    ) -> Result<bool> {
        let (state, revision, model) = (self.clone(), revision.clone(), model.clone());
        crate::blocking(move || Ok(state.note_load_changed(&revision, &model, load))).await
    }

    #[cfg(test)]
    pub(super) fn host_infos(&self) -> Vec<LocalHostInfo> {
        let published = self.monitor.published();
        published.catalog.host_infos(&self.resident_models(&published.catalog))
    }

    pub(super) fn publish_monitor(&self, config: &hosts::Config) {
        self.publish_monitor_catalog(config);
        self.monitor.wake.notify_one();
    }

    pub(super) fn publish_monitor_catalog(&self, config: &hosts::Config) {
        // Producers hold config to order updates. The observer only clones the
        // finished pointer and never takes config, probes or the child lock.
        let probes = lock(&self.probes);
        let mut next = MonitorCatalog {
            config: config.clone(),
            ..Default::default()
        };
        let mut stale = Vec::new();
        for host in config.hosts() {
            let probe = probes.get(&host.id);
            next.hosts
                .push(hosts::host_info_cached(
                    config, &host, probe,
                    self.ollama_lifecycle_consented(&host.id, config.config_epoch(&host.id)),
                    self.mlx_inventory.count(),
                ));
            if host.enabled {
                next.epochs
                    .insert(host.id.clone(), config.config_epoch(&host.id));
                if let Some(probe) = probe {
                    let first = next.loaded.len();
                    next.loaded.extend(probe.loaded.iter().cloned());
                    hosts::restrict_ollama_residency(
                        &mut next.loaded[first..],
                        config.inventory.get(&host.id).map_or(&[], Vec::as_slice),
                    );
                    if host.runtime == LocalRuntime::Ollama && probe.residency_stale {
                        stale.push(host.name);
                    }
                }
            }
        }
        drop(probes);
        next.residency_note = (!stale.is_empty()).then(|| {
            format!(
                "Could not refresh loaded models from Ollama (/api/ps) on {}",
                stale.join(", ")
            )
        });
        let next = Arc::new(next);
        self.monitor
            .update_published(|published| published.catalog = next);
    }

    #[cfg(test)]
    pub(super) fn residency_refresh_note(&self) -> Option<String> {
        self.monitor.published().catalog.residency_note.clone()
    }
}
