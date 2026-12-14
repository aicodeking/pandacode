use super::*;

#[tauri::command]
pub async fn local_models_overview(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    probe_lan: Option<bool>,
    probe_host_id: Option<String>,
) -> Result<LocalModelsOverview> {
    if probe_lan.is_some() || probe_host_id.is_some() {
        let discovery = state.inner().clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = discovery.refresh_discovery(&app, probe_lan.unwrap_or(false), probe_host_id.as_deref(), None).await {
                discovery.monitor.update_published(|published| published.refresh_note = Some(error));
                discovery.monitor.wake.notify_one();
            }
        });
    }
    let dir = state.dir.clone();
    let hardware = crate::blocking(move || Ok(hardware::sample(&dir.join("mlx-models")))).await?;
    state.mlx.refresh_status();
    let published = state.monitor.published();
    let snapshot = &published.catalog;
    let hosts = snapshot.host_infos(&state.resident_models(snapshot));
    let runtimes = [
        (
            LocalCatalogRuntime::Ollama,
            hosts::OLLAMA,
            installer::find_executable("ollama").is_some(),
        ),
        (
            LocalCatalogRuntime::Mlx,
            hosts::MLX,
            hardware.mlx_supported
                && (mlx_runtime::available() || state.mlx_available.load(Ordering::Acquire)),
        ),
    ]
    .into_iter()
    .filter_map(|(runtime, id, available)| {
        let host = hosts.iter().find(|host| host.id == id)?;
        Some(LocalRuntimeStatus {
            runtime,
            available: available || host.reachable,
            running: host.reachable,
            version: host.version.clone(),
            endpoint: host.url.clone(),
            detail: if host.reachable {
                None
            } else if runtime == LocalCatalogRuntime::Ollama {
                Some(installer::OLLAMA_SETUP.into())
            } else if !hardware.mlx_supported {
                Some("MLX requires Apple Silicon (macOS), or connect a LAN Mac host.".into())
            } else if !available {
                Some(mlx_runtime::MLX_SETUP.into())
            } else {
                Some("Load an installed model to start the managed MLX server.".into())
            },
        })
    })
    .collect();
    let models = catalog::models_for_catalog(&state, snapshot, &hardware);
    let downloads = lock(&state.downloads)
        .values()
        .map(|job| job.progress.clone())
        .collect();
    let default_model_key = snapshot.config.default_model_key.clone();
    let catalog_refreshed_at_ms = state.overlay.load().refreshed_at_ms;
    Ok(LocalModelsOverview {
        hardware,
        runtimes,
        hosts,
        models,
        downloads,
        default_model_key,
        monitor_preferences: state.monitor.preferences(),
        catalog_refreshed_at_ms,
    })
}

#[tauri::command]
pub async fn local_models_refresh_catalog(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
) -> Result<LocalCatalogRefreshResult> {
    let result = catalog::refresh(&state).await?;
    if state.refresh_mlx_inventory().await {
        changed(&app, "inventory");
    }
    changed(&app, "catalog");
    Ok(result)
}

#[tauri::command]
pub async fn local_models_install(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    model_id: String,
    host_id: Option<String>,
    runtime: Option<LocalRuntime>,
) -> Result<()> {
    if install_selected(Some(&app), &state, &model_id, host_id.as_deref(), runtime).await? {
        changed(&app, "installed");
    }
    Ok(())
}

pub(super) async fn install_selected(
    app: Option<&AppHandle>,
    state: &Arc<LocalModelsState>,
    model_id: &str,
    host_id: Option<&str>,
    runtime: Option<LocalRuntime>,
) -> Result<bool> {
    let (model, revision) = selected_model(state, model_id, host_id, runtime)?;
    installer::install(app, state, model, revision, || {
        if let Some(app) = app {
            changed(app, "inventory");
        }
    }).await
}

#[tauri::command]
pub fn local_models_cancel_install(
    state: State<'_, Arc<LocalModelsState>>,
    model_id: String,
    host_id: Option<String>,
) -> Result<()> {
    if host_id.is_none() && !model_id.starts_with("ollama-offer/") {
        return installer::cancel(&state, &model_id);
    }
    let (model, _) = selected_model(&state, &model_id, host_id.as_deref(), None)?;
    installer::cancel(&state, &model.id)
}

#[tauri::command]
pub async fn local_models_remove(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    model_id: String,
    host_id: Option<String>,
    runtime: Option<LocalRuntime>,
    confirmed_host_revision: Option<u64>,
) -> Result<()> {
    let (model, revision) = selected_model(&state, &model_id, host_id.as_deref(), runtime)?;
    installer::remove(&state, &model, &revision, confirmed_host_revision, || changed(&app, "inventory")).await?;
    changed(&app, "removed");
    Ok(())
}

#[tauri::command]
pub async fn local_models_load(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    model_id: String,
    host_id: Option<String>,
    runtime: Option<LocalRuntime>,
    confirmed: Option<bool>,
    confirmed_host_revision: Option<u64>,
) -> Result<()> {
    let (model, revision) = selected_model(&state, &model_id, host_id.as_deref(), runtime)?;
    installer::set_loaded(
        &state, &model, &revision, true, confirmed == Some(true), confirmed_host_revision,
    ).await?;
    changed(&app, "loaded");
    Ok(())
}

#[tauri::command]
pub async fn local_models_unload(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    model_id: String,
    host_id: Option<String>,
    runtime: Option<LocalRuntime>,
    confirmed: Option<bool>,
    confirmed_host_revision: Option<u64>,
) -> Result<()> {
    let (model, revision) = selected_model(&state, &model_id, host_id.as_deref(), runtime)?;
    installer::set_loaded(
        &state, &model, &revision, false, confirmed == Some(true), confirmed_host_revision,
    ).await?;
    changed(&app, "unloaded");
    Ok(())
}

#[tauri::command]
pub async fn local_models_set_default(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    model_key: Option<String>,
) -> Result<()> {
    let models = state.inner().clone();
    crate::blocking(move || models.set_default_model(model_key)).await?;
    changed(&app, "default");
    Ok(())
}

impl LocalModelsState {
    pub(super) fn set_default_model(&self, model_key: Option<String>) -> Result<()> {
        let _write = lock(&self.config_write);
        let config = lock(&self.config);
        if let Some(key) = &model_key {
            let (host_id, model_id) = key.split_once('/').ok_or("Choose an installed model.")?;
            let host = config.hosts().into_iter().find(|host| host.id == host_id)
                .filter(|host| host.enabled).ok_or("The model host is unavailable or disabled.")?;
            host.endpoint()?;
            let installed = if host_id == hosts::MLX {
                self.mlx_inventory.model_path(model_id).is_some()
            } else {
                config.inventory.get(host_id).is_some_and(|models| models.iter().any(|model| model.id == model_id))
            };
            if !installed {
                return Err("Install the model before choosing it as your default.".into());
            }
        }
        let mut next = config.clone();
        next.default_model_key = model_key;
        let config = self.persist_config(config, next)?;
        self.publish_monitor(&config);
        Ok(())
    }
}

#[tauri::command]
pub async fn local_models_save_host(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    input: LocalHostInput,
) -> Result<LocalHostInfo> {
    let result = hosts::save_host(&state, input).await?;
    changed(&app, "hostSaved");
    Ok(result)
}

#[tauri::command]
pub async fn local_models_delete_host(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    host_id: String,
) -> Result<()> {
    let models = state.inner().clone();
    crate::blocking(move || hosts::delete_host(&models, &host_id)).await?;
    changed(&app, "hostDeleted");
    Ok(())
}

#[tauri::command]
pub async fn local_models_test_host(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    host_id: Option<String>,
    origin_host_id: Option<String>,
    input: Option<LocalHostInput>,
) -> Result<LocalHostTestResult> {
    let result = hosts::test_host(&state, host_id, origin_host_id, input).await?;
    changed(&app, "hostTested");
    Ok(result)
}

pub(super) fn selected_model(
    state: &LocalModelsState,
    model_id: &str,
    host_id: Option<&str>,
    runtime: Option<LocalRuntime>,
) -> Result<(LocalCatalogModel, HostRevision)> {
    let published = state.monitor.published();
    let catalog = &published.catalog;
    let explicit_offer = model_id.strip_prefix("ollama-offer/").zip(host_id)
        .map(|(package, host)| catalog::model_key(host, package));
    let (mut model, host) = state.model_for_catalog(
        catalog, explicit_offer.as_deref().unwrap_or(model_id), host_id,
    )?;
    if model.id.starts_with("ollama-offer/") {
        (model, _) = state.model_for_catalog(catalog, &model.model_key, None)?;
    }
    if runtime.is_some_and(|runtime| runtime != model.runtime) {
        return Err("The selected model does not use that runtime.".into());
    }
    Ok((model, HostRevision::new(host, &catalog.config)))
}

pub(super) fn changed(app: &AppHandle, reason: &str) {
    let _ = app.emit(
        "local-models-changed",
        serde_json::json!({ "reason": reason }),
    );
}
