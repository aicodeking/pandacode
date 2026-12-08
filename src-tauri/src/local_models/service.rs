use super::*;

impl LocalModelsState {
    pub(super) fn app_data_dir(&self) -> &std::path::Path {
        &self.dir
    }

    pub(super) fn history_endpoint(&self, session: &str, host: &str) -> Result<Option<String>> {
        let path = self.dir.join(HISTORY_ENDPOINTS).join(history_endpoint_record(session));
        let mut endpoints: HashMap<String, String> =
            crate::secret_store::load(&path, "local conversation endpoint bindings")?;
        Ok(endpoints.remove(host))
    }

    pub(super) fn record_history_endpoint(&self, session: &str, host: &str, endpoint: String) -> Result<()> {
        let directory = self.dir.join(HISTORY_ENDPOINTS);
        std::fs::create_dir_all(&directory).map_err(|_| "Could not create local conversation endpoint storage.")?;
        let name = history_endpoint_record(session);
        crate::secret_store::update(&directory, &name, "local conversation endpoint bindings",
            |mut endpoints: HashMap<String, String>| {
                endpoints.insert(host.to_owned(), endpoint);
                endpoints
            })
    }

    /// Manage this in Tauri as `Arc<LocalModelsState>` before restoring the monitor.
    pub(crate) fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("Could not create local model settings directory: {error}"))?;
        let mut config = hosts::Config::load(&dir).unwrap_or_else(|error| {
            eprintln!("{error}");
            hosts::Config::default()
        });
        if let Err(error) = hosts::recover_credentials(&dir, &mut config) {
            eprintln!("{error}");
        }
        // Refreshable UI data can be discarded if it was interrupted or manually edited.
        let overlay = catalog::Overlay::load(&dir).unwrap_or_default();
        let monitor = monitor_window::Monitor::new(&dir);
        let revocation_gates = config.hosts().into_iter()
            .map(|host| {
                let epoch = config.config_epoch(&host.id);
                (host.id, Arc::new(RwLock::new(epoch)))
            })
            .collect();
        let state = Self {
            approved_scripts: Default::default(),
            dir,
            config: Mutex::new(config),
            config_write: Mutex::new(()),
            probes: Default::default(),
            draft_probe: Default::default(),
            discovery: Default::default(),
            mlx_available: AtomicBool::new(mlx_runtime::available()),
            overlay: published_snapshot::Published::new(overlay),
            overlay_write: Default::default(),
            operations: Default::default(),
            downloads: Default::default(),
            reserved_download_bytes: Default::default(),
            mlx: Default::default(),
            mlx_inventory: Default::default(),
            mlx_inventory_initialized: Arc::new(AtomicBool::new(false)),
            mlx_inventory_init: Default::default(),
            mlx_inventory_sync_init: Default::default(),
            mlx_inventory_change_pending: AtomicBool::new(false),
            monitor,
            monitor_hardware: Default::default(),
            telemetry: Default::default(),
            inference_view: Default::default(),
            last_checked_at_ms: Default::default(),
            revocation_gates: Mutex::new(revocation_gates),
            ollama_lifecycle_consent: Default::default(),
            ollama_inference_consent: Default::default(),
            active_turns: Default::default(),
            stopped: Default::default(),
        };
        state.publish_monitor(&lock(&state.config));
        Ok(state)
    }

    pub(crate) fn available(&self) -> bool {
        if crate::headless::active() {
            return !list_discovered_provider_models(self).is_empty();
        }
        let published = self.monitor.published();
        let config = &published.catalog.config;
        let configured = config
            .custom_hosts
            .iter()
            .chain(config.builtin_overrides.values())
            .any(|host| {
                host.enabled
                    && host.endpoint()
                        .is_ok_and(|endpoint| endpoint.scope != EndpointScope::External)
            });
        configured
            || installer::find_executable("ollama").is_some()
            || hardware::mlx_supported() && mlx_runtime::available()
    }

    #[cfg(test)]
    pub(super) fn config_snapshot_for_test(&self) -> hosts::Config {
        lock(&self.config).clone()
    }

    pub(super) fn host(&self, id: &str) -> Result<hosts::Host> {
        lock(&self.config)
            .hosts()
            .into_iter()
            .find(|host| host.id == id)
            .ok_or_else(|| "That model host is no longer configured.".into())
    }

    // Key updates and endpoint edits hold the same lock. Read them together so
    // an in-flight operation cannot send a replacement key to a previous URL.
    pub(super) fn key_for_host(&self, host: &hosts::Host) -> Result<Option<String>> {
        let config = lock(&self.config);
        if !config
            .hosts()
            .iter()
            .any(|current| current.same_config(host))
        {
            return Err("The model host changed. Retry with its current settings.".into());
        }
        Ok(host.key())
    }

    #[cfg(test)]
    pub(super) fn model(&self, id: &str, host_id: Option<&str>) -> Result<LocalCatalogModel> {
        let published = self.monitor.published();
        let catalog = &published.catalog;
        self.model_for_catalog(catalog, id, host_id)
            .map(|(model, _)| model)
    }

    pub(super) fn needs_mlx_inventory_for_key(&self, key: &str) -> bool {
        if !hardware::mlx_supported() || self.mlx_inventory_initialized.load(Ordering::Acquire) {
            return false;
        }
        let published = self.monitor.published();
        let resolved = if key.is_empty() || key == "default" {
            published.catalog.config.default_model_key.as_deref()
        } else {
            Some(key)
        };
        resolved.is_some_and(|key| {
            key.split_once('/').is_some_and(|(host, runtime_id)| {
                host == hosts::MLX && self.mlx_inventory.model_path(runtime_id).is_none()
            })
        })
    }

    /// Runs the initial MLX inventory scan at most once, coalescing concurrent callers so early
    /// sends before `defer_startup` never transiently fail and `start_mlx_inventory` skips
    /// redundant work once initialized. The catalog is always published before
    /// `mlx_inventory_initialized` is set, so a caller that sees it set never reads an empty catalog.
    /// It never clears the pending `"inventory"` change: only `start_mlx_inventory` takes it, so
    /// an early send cannot swallow the UI event.
    pub(super) async fn ensure_mlx_inventory_initialized(&self) {
        if self.mlx_inventory_initialized.load(Ordering::Acquire) {
            return;
        }
        let _async_guard = self.mlx_inventory_init.lock().await;
        if self.mlx_inventory_initialized.load(Ordering::Acquire) {
            return;
        }
        let dir = self.dir.clone();
        let inventory = self.mlx_inventory.clone();
        let overlay = self.overlay.load();
        let initialized = self.mlx_inventory_initialized.clone();
        let sync_init = self.mlx_inventory_sync_init.clone();
        // The scan runs off the async thread under the sync lock and leaves its result pending,
        // so a sync caller arriving before it is published finishes it instead of rescanning.
        let scanned = crate::blocking(move || {
            let mut pending = lock(&sync_init);
            if initialized.load(Ordering::Acquire) || pending.is_some() {
                return Ok(None);
            }
            let changed = inventory.refresh(&dir, &overlay);
            *pending = Some(changed);
            Ok(Some(changed))
        })
        .await;
        if let Err(error) = scanned {
            eprintln!("Could not refresh the MLX inventory: {error}");
            return;
        }
        let mut pending = lock(&self.mlx_inventory_sync_init);
        if let Some(pending_changed) = pending.take() {
            self.finish_mlx_inventory_init(pending_changed);
        }
    }

    /// Returns (and clears) whether a published initial scan changed the catalog without an
    /// `"inventory"` event yet, so exactly one caller (`start_mlx_inventory`) reports it.
    pub(super) fn take_mlx_inventory_change(&self) -> bool {
        self.mlx_inventory_change_pending.swap(false, Ordering::AcqRel)
    }

    pub(super) fn ensure_mlx_inventory_initialized_sync(&self) -> bool {
        if self.mlx_inventory_initialized.load(Ordering::Acquire) {
            return false;
        }
        let mut pending = lock(&self.mlx_inventory_sync_init);
        if self.mlx_inventory_initialized.load(Ordering::Acquire) {
            return false;
        }
        let changed = pending.take().unwrap_or_else(|| self.mlx_inventory.refresh(&self.dir, &self.overlay.load()));
        self.finish_mlx_inventory_init(changed);
        changed
    }

    /// Publishes a completed scan, then marks the inventory initialized. Callers hold the sync
    /// lock. A completed scan is final even while stopping (cancellation is terminal), so both
    /// paths mark it initialized the same way.
    fn finish_mlx_inventory_init(&self, changed: bool) {
        if changed {
            self.publish_monitor(&lock(&self.config));
            self.mlx_inventory_change_pending.store(true, Ordering::Release);
        }
        self.mlx_inventory_initialized.store(true, Ordering::Release);
    }

    pub(crate) async fn require_unattended_model(&self, key: &str) -> Result<()> {
        if self.needs_mlx_inventory_for_key(key) {
            self.ensure_mlx_inventory_initialized().await;
        }
        let (model, revision) = self.inference_model(key)?;
        if model.runtime != LocalRuntime::Ollama {
            return Ok(());
        }
        runner::require_unattended_ollama(&revision.host, &hosts::OllamaLocality::Local)?;
        if !hosts::ollama_can_load(&model) {
            return Err("Only verified-local Ollama models can run unattended.".into());
        }
        let active = self.register_host_request(&revision)?;
        let conn = active.cancellable(hosts::Connection::new(&revision.host, revision.key(self)?)).await?;
        let show = tokio::time::timeout(Duration::from_secs(5),
            active.cancellable(hosts::ollama_show(&conn, &model.runtime_model_id)))
            .await.ok().and_then(std::result::Result::ok);
        let known = self.discovered_model(&revision.host, &model.runtime_model_id);
        let locality = runner::ollama_dispatch_locality(&model.runtime_model_id, show.as_ref(), known.as_ref());
        revision.verify(self)?;
        runner::require_unattended_ollama(&revision.host, &locality)
    }

    pub(super) fn inference_model(&self, key: &str) -> Result<(LocalCatalogModel, HostRevision)> {
        match self.try_inference_model(key) {
            Ok(found) => Ok(found),
            Err(_) if self.needs_mlx_inventory_for_key(key) => {
                self.ensure_mlx_inventory_initialized_sync();
                self.try_inference_model(key)
            }
            Err(error) => Err(error),
        }
    }

    fn try_inference_model(&self, key: &str) -> Result<(LocalCatalogModel, HostRevision)> {
        let published = self.monitor.published();
        let catalog = &published.catalog;
        let config = &catalog.config;
        let key = if key.is_empty() || key == "default" {
            config.default_model_key.as_deref().ok_or("Choose an installed local model.")?
        } else {
            key
        };
        let (model, host) = self.model_for_catalog(catalog, key, None)?;
        if !model.installed {
            return Err("Install or discover this model before starting a conversation.".into());
        }
        Ok((model, HostRevision::new(host, config)))
    }

    pub(super) fn model_for_catalog(
        &self,
        catalog: &MonitorCatalog,
        id: &str,
        host_id: Option<&str>,
    ) -> Result<(LocalCatalogModel, hosts::Host)> {
        let hardware = SystemHardware {
            mlx_supported: hardware::mlx_supported(),
            ..Default::default()
        };
        let hosts = catalog.config.hosts();
        let model = catalog::models_for_catalog(self, catalog, &hardware)
            .into_iter()
            .find(|model| {
                host_id.is_none_or(|id| model.host_id == id)
                    && (model.id == id
                        || host_id.is_some()
                            && model.runtime_model_id == id
                            && !model.id.starts_with("ollama-offer/"))
            })
            .or_else(|| {
                let keyed = id.split_once('/');
                let (host, package) = match host_id {
                    Some(host) => (
                        host,
                        keyed
                            .filter(|(prefix, _)| {
                                *prefix == "ollama-offer"
                                    || hosts.iter().any(|h| {
                                        h.id == *prefix && h.runtime == LocalRuntime::Ollama
                                    })
                            })
                            .map_or(id, |(_, package)| package),
                    ),
                    None => keyed?,
                };
                let host = hosts.iter().find(|current| current.id == host)?;
                catalog::ollama_package_for_host(host, package, &hardware)
            })
            .ok_or("That model is unavailable on the selected host.")?;
        let host = hosts
            .into_iter()
            .find(|host| host.id == model.host_id)
            .ok_or("That model host is no longer configured.")?;
        if !host.enabled {
            return Err("The model host is disabled.".into());
        }
        Ok((model, host))
    }

    pub(super) fn discovered_model(&self, host: &hosts::Host, id: &str) -> Option<hosts::Discovered> {
        lock(&self.config)
            .inventory
            .get(&host.id)?
            .iter()
            .find(|model| model.id == id)
            .cloned()
    }

    #[cfg(test)]
    pub(super) fn remember_discovered(
        &self,
        host: &hosts::Host,
        start_epoch: (u64, u64),
        found: hosts::Discovered,
    ) -> Result<()> {
        let id = found.id.clone();
        self.merge_discovered(host, start_epoch, &id, |current| *current = found)?;
        Ok(())
    }

    pub(super) fn merge_discovered(
        &self,
        host: &hosts::Host,
        start_epoch: (u64, u64),
        model_id: &str,
        observe: impl FnOnce(&mut hosts::Discovered),
    ) -> Result<hosts::Discovered> {
        let _write = lock(&self.config_write);
        let config = lock(&self.config);
        let entry = config.inventory.get(&host.id)
            .and_then(|inventory| inventory.iter().find(|model| model.id == model_id));
        let mut found = entry.cloned().unwrap_or_else(|| hosts::Discovered::new(model_id.into()));
        if config.probe_epoch(&host.id) != start_epoch
            || !config
                .hosts()
                .iter()
                .any(|current| current.same_config(host))
        {
            return Ok(found);
        }
        observe(&mut found);
        if entry == Some(&found) {
            return Ok(found);
        }
        let mut next = config.clone();
        let inventory = next.inventory.entry(host.id.clone()).or_default();
        if let Some(previous) = inventory.iter_mut().find(|model| model.id == model_id) {
            *previous = found.clone();
        } else {
            inventory.push(found.clone());
        }
        let config = self.persist_config(config, next)?;
        self.publish_monitor(&config);
        Ok(found)
    }

    // The caller holds config_write until it publishes its saved state.
    pub(super) fn persist_config<'a>(
        &'a self,
        current: MutexGuard<'a, hosts::Config>,
        next: hosts::Config,
    ) -> Result<MutexGuard<'a, hosts::Config>> {
        drop(current);
        next.save(&self.dir).map_err(|error| format!("Could not save Local Models settings: {error}"))?;
        let mut current = lock(&self.config);
        *current = next;
        Ok(current)
    }

    pub(super) fn revocation_gate(&self, host: &str) -> Arc<RwLock<u64>> {
        lock(&self.revocation_gates)
            .entry(host.to_owned())
            .or_default()
            .clone()
    }

    pub(super) fn register_host_request(&self, revision: &HostRevision) -> Result<HostRequest<'_>> {
        let host_id = revision.host.id.clone();
        let gate = self.revocation_gate(&host_id);
        let admission = gate.read().unwrap_or_else(|error| error.into_inner());
        revision.verify(self)?;
        let cancel = Arc::new(Cancellation::default());
        lock(&self.active_turns)
            .entry(host_id.clone())
            .or_default()
            .push(cancel.clone());
        drop(admission);
        Ok(HostRequest {
            state: self,
            host_id,
            gate,
            epoch: revision.epoch,
            cancel,
        })
    }

    pub(super) fn ollama_lifecycle_consented(&self, id: &str, epoch: u64) -> bool {
        lock(&self.ollama_lifecycle_consent).get(id).copied() == Some(epoch)
    }

    pub(super) fn ollama_inference_consented(&self, id: &str, epoch: u64) -> bool {
        lock(&self.ollama_inference_consent).get(id).copied() == Some(epoch)
    }

    pub(super) fn grant_ollama_inference_consent(&self, revision: &HostRevision) -> Result<()> {
        self.grant_ollama_consent(revision, &self.ollama_inference_consent).map(|_| ())
    }

    pub(super) fn grant_ollama_lifecycle_consent(&self, revision: &HostRevision) -> Result<()> {
        if self.grant_ollama_consent(revision, &self.ollama_lifecycle_consent)? {
            self.publish_monitor(&lock(&self.config));
            if let Some(app) = self.monitor.app() {
                changed(app, "hostConsent");
            }
        }
        Ok(())
    }

    pub(super) fn grant_ollama_consent(
        &self,
        revision: &HostRevision,
        consent: &Mutex<HashMap<String, u64>>,
    ) -> Result<bool> {
        let config = lock(&self.config);
        if !revision.matches(&config) || revision.host.runtime != LocalRuntime::Ollama {
            return Err("The Ollama host changed before consent could be recorded.".into());
        }
        let previous = lock(consent).insert(revision.host.id.clone(), revision.epoch);
        Ok(previous != Some(revision.epoch))
    }

    // Called with the host's gate write-locked while committing the new epoch.
    pub(super) fn cancel_turns_for_host(&self, host_id: &str) {
        lock(&self.ollama_lifecycle_consent).remove(host_id);
        lock(&self.ollama_inference_consent).remove(host_id);
        if let Some(turns) = lock(&self.active_turns).remove(host_id) {
            for turn in turns {
                turn.cancel();
            }
        }
    }

    pub(super) fn probe_epoch(&self, host: &hosts::Host) -> Option<(u64, u64)> {
        let config = lock(&self.config);
        (host.enabled
            && config
                .hosts()
                .iter()
                .any(|current| current.same_config(host)))
        .then(|| config.probe_epoch(&host.id))
    }

    pub(super) fn operation(&self, model_id: &str) -> Result<Operation<'_>> {
        let mut running = lock(&self.operations);
        if self.stopped.is_cancelled() {
            return Err("PandaCode is shutting down.".into());
        }
        if !running.insert(model_id.to_owned()) {
            return Err("An operation is already in progress for this model.".into());
        }
        Ok(Operation {
            state: self,
            model_id: model_id.to_owned(),
        })
    }
}
