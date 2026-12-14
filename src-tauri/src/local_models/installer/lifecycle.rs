use super::*;

pub(in crate::local_models) async fn remove(
    state: &Arc<LocalModelsState>,
    model: &LocalCatalogModel,
    revision: &HostRevision,
    confirmed_host_revision: Option<u64>,
    inventory_changed: impl FnOnce(),
) -> Result<()> {
    if confirmed_host_revision != Some(revision.epoch) {
        return Err("Confirm removal for the current model host settings.".into());
    }
    let _operation = state.operation(&model.id)?;
    let host = &revision.host;
    revision.verify(state)?;
    match model.runtime {
        LocalRuntime::Ollama => {
            let active = state.register_host_request(revision)?;
            let conn = active.cancellable(hosts::Connection::new(host, revision.key(state)?)).await?;
            let request = conn
                .request(Method::DELETE, "/api/delete")
                .timeout(Duration::from_secs(15))
                .json(&json!({"model":model.runtime_model_id}));
            let mut sent = false;
            let result = active.cancellable(async {
                sent = true;
                hosts::receive(request).await
            }).await;
            let reconcile = match result {
                Ok(response) if response.status() != reqwest::StatusCode::NOT_FOUND => {
                    let _admission = active.admit().map_err(|_| DELETE_UNCERTAIN.to_owned())?;
                    hosts::require_success(response)?;
                    false
                }
                Err(error) if !sent => return Err(error),
                _ => {
                    active.cancellable(async {
                        let found = tokio::time::timeout(Duration::from_millis(1500),
                            hosts::ollama_inventory_entry(&conn, &model.runtime_model_id))
                            .await.map_err(|_| DELETE_UNCERTAIN.to_owned())??;
                        if found.is_some() {
                            return Err(DELETE_UNCERTAIN.into());
                        }
                        Ok(())
                    }).await.map_err(|_| DELETE_UNCERTAIN.to_owned())?;
                    true
                }
            };
            record_removal(state, revision, model).await?;
            if reconcile {
                inventory_changed();
            }
        }
        LocalRuntime::Mlx if host.id == hosts::MLX => {
            let _lease = state
                .mlx
                .exclusive
                .try_lock()
                .map_err(|_| "MLX is busy with another operation.")?;
            let path =
                managed_path(&state.dir, &model.runtime_model_id).ok_or("Invalid MLX model.")?;
            if !path.exists() && mlx_path(&state.dir, &model.runtime_model_id).is_some() {
                return Err("This model lives in your Hugging Face cache. Remove it through your Hugging Face cache manager.".into());
            }
            state.mlx.unload(&model.id).await?;
            let root = state.dir.join("mlx-models");
            remove_dir(&root, &path).await?;
            if let Some(stage) = staging_parent(&state.dir, &model.runtime_model_id) {
                remove_dir(&root, &stage).await?;
            }
            state.refresh_mlx_inventory().await;
            record_removal(state, revision, model).await?;
        }
        _ => return Err("Remove this model using the server that hosts it.".into()),
    }
    state.monitor.wake.notify_one();
    Ok(())
}

async fn record_removal(state: &Arc<LocalModelsState>, revision: &HostRevision, model: &LocalCatalogModel) -> Result<()> {
    let (state, revision, model) = (state.clone(), revision.clone(), model.clone());
    crate::blocking(move || state.note_removed(&revision, &model)).await
}

pub(super) const DELETE_UNCERTAIN: &str = "Ollama removal outcome is uncertain; check the inventory on the previous server.";

pub(in crate::local_models) async fn set_loaded(
    state: &Arc<LocalModelsState>,
    model: &LocalCatalogModel,
    revision: &HostRevision,
    load: bool,
    confirmed: bool,
    confirmed_host_revision: Option<u64>,
) -> Result<()> {
    let _operation = state.operation(&model.id)?;
    let host = &revision.host;
    revision.verify(state)?;
    if model.runtime == LocalRuntime::Ollama
        && confirmed
        && confirmed_host_revision != Some(revision.epoch)
    {
        return Err("The Ollama host changed or its confirmation revision is missing. Review the current host and confirm again.".into());
    }
    if model.runtime == LocalRuntime::Ollama && !hosts::ollama_can_load(model) {
        return Err(
            "Ollama Cloud models are hosted remotely and do not support local Load/Unload".into(),
        );
    }
    if load && !model.installed {
        return Err("Install the model before loading it.".into());
    }
    match model.runtime {
        LocalRuntime::Ollama => {
            let key = revision.key(state)?;
            let active = state.register_host_request(revision)?;
            let conn = active.cancellable(hosts::Connection::new(host, key)).await?;
            let show = active.cancellable(async {
                hosts::ollama_show(&conn, &model.runtime_model_id)
                    .await
                    .map_err(|error| format!("Could not verify local Ollama execution: {error}"))
            }).await?;
            match hosts::ollama_locality(&show) {
                hosts::OllamaLocality::Local => {}
                hosts::OllamaLocality::Cloud(_) => return Err(
                    "Ollama Cloud models are hosted remotely and do not support local Load/Unload".into(),
                ),
                hosts::OllamaLocality::Unknown => return Err(
                    "Could not verify local Ollama execution from /api/show.".into(),
                ),
            }

            {
                let _admission = active.admit()?;
                if confirmed {
                    state.grant_ollama_lifecycle_consent(revision)?;
                } else if !state.ollama_lifecycle_consented(&host.id, revision.epoch) {
                    return Err("Ollama cannot enforce local-only dispatch server-side. Explicit confirmation is required to load or unload this model.".into());
                }
            }

            let keep_alive = if load { json!("10m") } else { json!(0) };
            let request = conn
                .request(Method::POST, "/api/generate")
                .timeout(Duration::from_secs(150))
                .json(&json!({"model":model.runtime_model_id,"stream":false,"keep_alive":keep_alive}));
            let mut dispatched = false;
            let outcome = active.cancellable(async {
                let epoch = state.probe_epoch(host).ok_or("The Ollama host changed.")?;
                hosts::commit_ollama_loaded(state, host, epoch, Instant::now(), crate::local_models::now_ms(), None);
                dispatched = true;
                hosts::receive(request).await
            }).await;
            let action = if load { "loading" } else { "unloading" };
            let uncertain = |reason| format!(
                "Ollama outcome is uncertain after {action} the model ({reason}); verify residency on the previous server."
            );
            let response = outcome.map_err(|error| {
                if dispatched { uncertain(error) } else { error }
            })?;
            let response = {
                let _admission = active.admit().map_err(uncertain)?;
                hosts::require_success(response)?
            };
            let confirmation = active.cancellable(async {
                let reply = hosts::response_json(response).await?;
                if reply["done"] != true {
                    return Err("Ollama did not confirm completion".into());
                }
                Ok(())
            }).await;
            {
                let _admission = active.admit().map_err(uncertain)?;
                if let Err(error) = confirmation {
                    return Err(uncertain(error));
                }
            }
            if !state.record_load_change(revision, model, load).await.map_err(uncertain)? {
                return Err(uncertain("host settings changed before recording residency".into()));
            }
            hosts::refresh_ollama_loaded(state, revision).await;
        }
        LocalRuntime::Mlx if host.id == hosts::MLX => {
            if load {
                manual_mlx_load(state, revision, async {
                    let path = mlx_path(&state.dir, &model.runtime_model_id)
                        .ok_or("Install this MLX model first.")?;
                    load_verified_mlx(state, model, &path, revision).await?;
                    state.record_load_change(revision, model, true).await?;
                    Ok(())
                }).await?;
            } else {
                let _lease = state.mlx.exclusive.try_lock()
                    .map_err(|_| "MLX is busy with another operation.")?;
                state.mlx.unload(&model.id).await?;
                state.record_load_change(revision, model, false).await?;
            }
        }
        _ => return Err("Load and unload this model on its server.".into()),
    }
    state.monitor.wake.notify_one();
    Ok(())
}

pub(in crate::local_models) async fn manual_mlx_load(
    state: &LocalModelsState,
    revision: &HostRevision,
    start: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    let _lease = state.mlx.exclusive.try_lock()
        .map_err(|_| "MLX is busy with another operation.")?;
    let active = state.register_host_request(revision)?;
    active.cancellable(start).await
}

pub(super) async fn load_verified_mlx(
    state: &LocalModelsState,
    model: &LocalCatalogModel,
    path: &Path,
    revision: &HostRevision,
) -> Result<()> {
    let identity = verify_mlx_installation(&state.dir, &model.runtime_model_id, path).await?;
    if identity.manifest.is_none() {
        return Err(
            "Imported MLX cache is unverified — reinstall/verify via Local Models before loading"
                .into(),
        );
    }
    revision.verify(state)?;
    state
        .mlx
        .start(state, model, identity, &revision.host, revision.epoch)
        .await
}
