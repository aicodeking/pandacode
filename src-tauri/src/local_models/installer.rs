use super::{
    catalog, hardware, hosts, lock, types::*, Cancellation, HostRevision, LocalModelsState,
    ResponseLines,
};

use crate::Result;

use reqwest::{header, Method, StatusCode};

use serde::{Deserialize, Serialize};

use serde_json::{json, Value};

use sha2::{Digest, Sha256};

use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tauri::{AppHandle, Emitter};

use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

pub(super) const OLLAMA_SETUP: &str =
    "Start Ollama first (e.g. ollama serve) before installing Ollama models";

const DISK_HEADROOM: u64 = 2 * hardware::GIB;

pub(super) struct Reservation<'a> {
    shared: &'a Mutex<u64>,
    remaining: u64,
}

impl<'a> Reservation<'a> {
    pub fn new(shared: &'a Mutex<u64>) -> Self {
        Self {
            shared,
            remaining: 0,
        }
    }

    pub fn add(&mut self, bytes: u64, disk_free: impl FnOnce() -> Option<u64>) -> Result<()> {
        if bytes == 0 {
            return Ok(());
        }
        let mut reserved = lock(self.shared);
        let free = disk_free().ok_or("Could not determine free disk space for the MLX model.")?;
        if free.saturating_sub(DISK_HEADROOM).saturating_sub(*reserved) < bytes {
            return Err("There is not enough free disk space for this MLX model and other active downloads.".into());
        }
        *reserved += bytes;
        self.remaining += bytes;
        Ok(())
    }

    pub fn written(&mut self, bytes: u64) {
        debug_assert!(bytes <= self.remaining);
        self.remaining -= bytes;
        *lock(self.shared) -= bytes;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        *lock(self.shared) -= self.remaining;
    }
}

const THROTTLE: Duration = Duration::from_millis(100);

pub(super) struct Download {
    pub cancel: Arc<Cancellation>,
    pub progress: LocalModelDownloadProgress,
}

struct Progress<'a> {
    app: Option<&'a AppHandle>,
    state: &'a LocalModelsState,
    value: LocalModelDownloadProgress,
    last_emit: Instant,
    started: Instant,
    base: u64,
}

impl Progress<'_> {
    fn publish(&mut self, phase: DownloadPhase, status: &str, immediate: bool) {
        self.value.phase = phase;
        self.value.status_text = status.into();
        self.value.percent = self
            .value
            .total_bytes
            .filter(|total| *total > 0)
            .map(|total| (100.0 * self.value.downloaded_bytes as f64 / total as f64).min(100.0));
        let elapsed = self.started.elapsed().as_secs_f64();
        self.value.speed_bytes_per_sec = (phase == DownloadPhase::Downloading && elapsed > 0.15)
            .then(|| self.value.downloaded_bytes.saturating_sub(self.base) as f64 / elapsed);
        if immediate || self.last_emit.elapsed() >= THROTTLE {
            self.last_emit = Instant::now();
            if let Some(entry) = lock(&self.state.downloads).get_mut(&self.value.model_id) {
                entry.progress = self.value.clone();
            }
            if let Some(app) = self.app {
                let _ = app.emit("local-models-download", self.value.clone());
            }
        }
    }
}

pub(super) async fn install(
    app: Option<&AppHandle>,
    state: &Arc<LocalModelsState>,
    model: LocalCatalogModel,
    revision: HostRevision,
    inventory_changed: impl FnOnce(),
) -> Result<bool> {
    let host = &revision.host;
    let entry_runtime = match model.runtime {
        LocalRuntime::Mlx if catalog::matching(LocalRuntime::Mlx, &model.runtime_model_id).is_some()
            || state.overlay.load().offers_model(&model.runtime_model_id) => LocalCatalogRuntime::Mlx,
        LocalRuntime::Ollama if catalog::matching(LocalRuntime::Ollama, &model.runtime_model_id).is_some()
            => LocalCatalogRuntime::Ollama,
        _ => return Err("This model is not available from the Local Models catalog.".into()),
    };
    if model.runtime == LocalRuntime::Mlx && (host.id != hosts::MLX || !hardware::mlx_supported()) {
        return Err("MLX downloads require an Apple Silicon Mac and the built-in MLX host.".into());
    }
    if !host.enabled {
        return Err("Enable the model host before installing models.".into());
    }
    if model.runtime == LocalRuntime::Mlx && !super::mlx_runtime::installed().await {
        return Err(super::mlx_runtime::MLX_SETUP.into());
    }
    let _operation = state.operation(&model.id)?;
    let active = (model.runtime == LocalRuntime::Ollama)
        .then(|| state.register_host_request(&revision))
        .transpose()?;
    let cancel = Arc::new(Cancellation::default());
    let now = Instant::now();
    let mut progress = Progress {
        app,
        state,
        last_emit: now,
        started: now,
        base: 0,
        value: LocalModelDownloadProgress {
            model_id: model.id.clone(),
            runtime: entry_runtime,
            host_id: model.host_id.clone(),
            phase: DownloadPhase::Queued,
            downloaded_bytes: 0,
            total_bytes: Some(model.download_bytes),
            percent: Some(0.0),
            speed_bytes_per_sec: None,
            status_text: "Queued".into(),
            error: None,
        },
    };
    {
        // Serialize registration with host changes so a newly queued job cannot
        // miss a concurrent disable or delete.
        let config = lock(&state.config);
        if !revision.matches(&config) {
            return Err("The model host changed before the download started.".into());
        }
        let mut downloads = lock(&state.downloads);
        // Only active downloads need a cancellation handle. Retain a bounded list of
        // terminal results for a Settings page that mounted after an event.
        if downloads.len() >= 64 {
            downloads.retain(|_, job| {
                !matches!(
                    job.progress.phase,
                    DownloadPhase::Completed | DownloadPhase::Cancelled | DownloadPhase::Error
                )
            });
        }
        downloads.insert(
            model.id.clone(),
            Download {
                cancel: cancel.clone(),
                progress: progress.value.clone(),
            },
        );
    }
    progress.publish(DownloadPhase::Queued, "Queued", true);
    progress.publish(DownloadPhase::Resolving, "Resolving files", true);
    let mut dispatched = false;
    let mut outcome_unconfirmed = false;
    let result = until_cancelled(state, &cancel, async {
        match entry_runtime {
            LocalCatalogRuntime::Ollama => active.as_ref().expect("Ollama pull request").cancellable(
                pull_ollama(state, &revision, &model, &mut progress, &mut dispatched, &mut outcome_unconfirmed)
            ).await.map(|()| None),
            LocalCatalogRuntime::Mlx => download_mlx(&state.dir, &model.runtime_model_id, &mut progress)
                .await.map(Some),
        }
    }).await;
    let result = match result {
        Some(Ok(Some(install))) => {
            // Renaming the verified directory commits the install. Cancellation can
            // no longer interrupt retirement, inventory publication or completion.
            install.finish(&progress).await;
            Some(Ok(()))
        }
        other => other.map(|result| result.map(|_| ())),
    };
    let result = if !matches!(&result, Some(Ok(()))) && entry_runtime == LocalCatalogRuntime::Mlx {
        let path =
            staging_parent(&state.dir, &model.runtime_model_id).ok_or("Invalid MLX repository.")?;
        cleanup_mlx(&state.dir.join("mlx-models"), &path, result).await
    } else {
        result
    };
    if entry_runtime == LocalCatalogRuntime::Mlx && !matches!(&result, Some(Ok(()))) {
        state.refresh_mlx_inventory().await;
    }
    if result.is_none() && !dispatched {
        progress.publish(DownloadPhase::Cancelled, "Cancelled", true);
        return Ok(false);
    }
    if dispatched && (result.is_none() || outcome_unconfirmed) {
        let active = active.as_ref().expect("Ollama pull request");
        if active.admit().is_ok() {
            progress.publish(DownloadPhase::Verifying, "Pull interrupted; checking server inventory", true);
            let reconciled = active.cancellable(async {
                tokio::time::timeout(Duration::from_millis(1500), async {
                    let epoch = state.probe_epoch(host).ok_or("The Ollama host changed.")?;
                    let conn = hosts::Connection::new(host, revision.key(state)?).await?;
                    let found = hosts::ollama_inventory_entry(&conn, &model.runtime_model_id).await?;
                    Ok((epoch, found))
                }).await.map_err(|_| "The Ollama inventory check timed out.".to_owned())?
            }).await;
            let reconciled = match reconciled {
                Ok((epoch, found)) => {
                    let installed = found.is_some();
                    let (state, revision, model) = (state.clone(), revision.clone(), model.clone());
                    crate::blocking(move || state.reconcile_ollama_install(&revision, &model, epoch, found))
                        .await.map(|changed| (installed, changed))
                }
                Err(error) => Err(error),
            };
            if matches!(reconciled, Ok((_, true))) {
                inventory_changed();
            }
            let observation = match reconciled {
                Ok((true, _)) => "the host currently lists the model",
                Ok((false, _)) => "the host currently does not list the model",
                Err(ref error) => error,
            };
            let reason = if result.is_none() { "cancellation" } else { "the download connection was interrupted" };
            let error = format!("Ollama pull outcome is uncertain after {reason}; {observation}.");
            progress.value.error = Some(error.clone());
            progress.publish(DownloadPhase::Error, "Pull interrupted after dispatch", true);
            return Err(error);
        }
    }
    if let Err(error) = active.as_ref().map(|active| active.admit()).transpose() {
        let error = if dispatched {
            "Ollama pull outcome is uncertain after the host changed; verify installation on the previous server.".into()
        } else {
            error
        };
        progress.value.error = Some(error.clone());
        progress.publish(DownloadPhase::Error, "Install failed", true);
        return Err(error);
    }
    match result {
        Some(Ok(())) => {
            if let Some(total) = progress.value.total_bytes {
                progress.value.downloaded_bytes = total;
            }
            if entry_runtime == LocalCatalogRuntime::Ollama {
                let (state, revision, model) = (state.clone(), revision.clone(), model.clone());
                if let Err(error) = crate::blocking(move || state.note_installed(&revision, &model)).await {
                    progress.value.error = Some(error.clone());
                    progress.publish(
                        DownloadPhase::Error,
                        "Could not save the installed model",
                        true,
                    );
                    return Err(error);
                }
            } else {
                state.record_load_change(&revision, &model, true).await?;
            }
            progress.publish(DownloadPhase::Completed, "Installed", true);
            state.monitor.wake.notify_one();
            Ok(true)
        }
        Some(Err(error)) => {
            progress.value.error = Some(error.clone());
            progress.publish(DownloadPhase::Error, "Install failed", true);
            Err(error)
        }
        None => {
            progress.publish(DownloadPhase::Cancelled, "Cancelled", true);
            Ok(false)
        }
    }
}

async fn until_cancelled<T>(
    state: &LocalModelsState,
    cancel: &Cancellation,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        _ = state.stopped.cancelled() => None,
        result = work => Some(result),
    }
}

pub(super) fn cancel(state: &LocalModelsState, id: &str) -> Result<()> {
    let downloads = lock(&state.downloads);
    let job = downloads
        .get(id)
        .ok_or("No download exists for this model.")?;
    if matches!(
        job.progress.phase,
        DownloadPhase::Queued
            | DownloadPhase::Resolving
            | DownloadPhase::Downloading
            | DownloadPhase::Verifying
    ) {
        job.cancel.cancel();
    }
    Ok(())
}

pub(super) fn cancel_host(state: &LocalModelsState, id: &str) {
    for job in lock(&state.downloads)
        .values()
        .filter(|job| job.progress.host_id == id)
    {
        job.cancel.cancel();
    }
}

fn io_error(error: std::io::Error) -> String {
    hosts::redact_error(&format!("Could not write the model cache: {error}"), None)
}

pub(super) fn find_executable(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    };
    std::env::split_paths(&paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}

fn limit(text: &str, max: usize) -> String {
    text[..text.floor_char_boundary(max.min(text.len()))].into()
}

mod ollama;
pub(super) use ollama::*;
mod cache;
pub(super) use cache::*;
mod verification;
pub(super) use verification::*;
mod huggingface;
use huggingface::*;
mod publish;
use publish::*;
mod storage;
pub(super) use storage::*;
mod lifecycle;
pub(super) use lifecycle::*;
#[cfg(test)]
mod tests;
