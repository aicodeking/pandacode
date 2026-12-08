//! Local inference, model management and the local monitor. Startup restores local files
//! and window state only. Remote requests originate in explicit commands or inference.

mod catalog;
mod hardware;
mod hosts;
mod installer;
mod mlx_runtime;
pub(crate) mod monitor_window;
mod published_snapshot;
pub(crate) mod runner;
mod tools;
mod types;
pub(crate) mod unicode;

pub(crate) const DESKTOP_REVIEW_REQUIRED: &str =
    "Local Models tasks require full review on the desktop app. Choose Ask or Auto mode.";

pub(crate) fn require_desktop_review(provider: &str, mode: Option<&str>) -> Result<()> {
    if provider == "local" && mode == Some("full") {
        return Err(DESKTOP_REVIEW_REQUIRED.into());
    }
    Ok(())
}

pub(crate) const LOCAL_WORKERS_REQUIRE_DESKTOP: &str =
    "Teams with Local Models workers must run from the desktop app.";

pub(crate) fn require_team_review(
    provider: &str,
    mode: &str,
    config: &crate::architect::TeamConfig,
) -> Result<()> {
    require_desktop_review(provider, Some(mode))?;
    if config.workers.iter().chain(&config.catalog).any(|worker| worker.provider == "local") {
        return Err(LOCAL_WORKERS_REQUIRE_DESKTOP.into());
    }
    Ok(())
}

pub(crate) fn require_saved_team_review(store: &crate::storage::Store, session: &str) -> Result<()> {
    use rusqlite::OptionalExtension;
    let saved: Option<String> = store.db.query_row(
        "SELECT content FROM architect_teams WHERE session_id=?1", [session], |row| row.get(0),
    ).optional().map_err(|error| error.to_string())?;
    let Some(saved) = saved else { return Ok(()); };
    let task = store.session(session)?;
    require_desktop_review(&task.provider, Some(&task.mode))?;
    let team: serde_json::Value = serde_json::from_str(&saved).map_err(|_| "Invalid saved team.")?;
    if let Some(lead) = team.pointer("/pendingSetup/architect/provider").and_then(serde_json::Value::as_str) {
        require_desktop_review(lead, Some(&task.mode))?;
    }
    for path in ["/config/workers", "/config/catalog", "/workers", "/pendingSetup/config/workers", "/pendingSetup/config/catalog"] {
        if team.pointer(path).and_then(serde_json::Value::as_array).is_some_and(|workers| {
            workers.iter().any(|worker| worker["provider"] == "local")
        }) {
            return Err(LOCAL_WORKERS_REQUIRE_DESKTOP.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

pub(crate) use hosts::list_discovered_provider_models;

pub(crate) use monitor_window::restore_monitor_if_pinned;

pub(crate) use types::*;

use crate::Result;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard,
    },
    time::{Duration, Instant},
};

use tauri::{AppHandle, Emitter, State};

use tokio::sync::Notify;

pub(crate) struct LocalModelsState {
    pub(crate) approved_scripts: crate::run_script::ApprovedScripts,
    dir: PathBuf,
    config: Mutex<hosts::Config>,
    // Serialize writers across the durable save without blocking config readers.
    config_write: Mutex<()>,
    probes: Mutex<HashMap<String, hosts::Probe>>,
    draft_probe: Mutex<Option<hosts::DraftProbe>>,
    discovery: tokio::sync::Mutex<()>,
    mlx_available: AtomicBool,
    overlay: published_snapshot::Published<catalog::Overlay>,
    overlay_write: Mutex<()>,
    operations: Mutex<HashSet<String>>,
    downloads: Mutex<HashMap<String, installer::Download>>,
    reserved_download_bytes: Mutex<u64>,
    mlx: mlx_runtime::Runtime,
    mlx_inventory: Arc<catalog::MlxInventory>,
    mlx_inventory_initialized: Arc<AtomicBool>,
    mlx_inventory_init: tokio::sync::Mutex<()>,
    /// Holds a finished initial scan (its `changed` result) until it is published.
    mlx_inventory_sync_init: Arc<Mutex<Option<bool>>>,
    /// Set when the initial scan published a changed catalog that no `"inventory"` event has
    /// announced yet (e.g. a sync caller published a cancelled async scan's result).
    mlx_inventory_change_pending: AtomicBool,
    monitor: monitor_window::Monitor,
    monitor_hardware: monitor_window::HardwareCache,
    telemetry: Mutex<InferenceRuns>,
    inference_view: published_snapshot::Published<InferenceView>,
    last_checked_at_ms: AtomicU64,
    revocation_gates: Mutex<HashMap<String, Arc<RwLock<u64>>>>,
    ollama_lifecycle_consent: Mutex<HashMap<String, u64>>,
    ollama_inference_consent: Mutex<HashMap<String, u64>>,
    active_turns: Mutex<HashMap<String, Vec<Arc<Cancellation>>>>,
    stopped: Cancellation,
}

#[derive(Clone, Default)]
struct PublishedMonitorSnapshotState {
    catalog: Arc<MonitorCatalog>,
    preferences: LocalMonitorPreferences,
    refresh_note: Option<String>,
}

#[derive(Default)]
struct MonitorCatalog {
    config: hosts::Config,
    hosts: Vec<LocalHostInfo>,
    epochs: HashMap<String, u64>,
    loaded: Vec<LocalLoadedModel>,
    residency_note: Option<String>,
}

impl MonitorCatalog {
    fn host_infos(&self, loaded: &[LocalLoadedModel]) -> Vec<LocalHostInfo> {
        let mut hosts = self.hosts.clone();
        for host in &mut hosts {
            host.loaded_model_count = loaded.iter().filter(|model| model.host_id == host.id).count();
            if host.id == hosts::MLX {
                host.reachable |= host.loaded_model_count > 0;
            }
        }
        hosts
    }
}

#[derive(Clone)]
struct HostRevision {
    host: hosts::Host,
    epoch: u64,
}

impl HostRevision {
    fn new(host: hosts::Host, config: &hosts::Config) -> Self {
        Self {
            epoch: config.config_epoch(&host.id),
            host,
        }
    }

    fn matches(&self, config: &hosts::Config) -> bool {
        self.host.enabled
            && config.config_epoch(&self.host.id) == self.epoch
            && config
                .hosts()
                .iter()
                .any(|host| host.same_config(&self.host))
    }

    fn verify(&self, state: &LocalModelsState) -> Result<()> {
        if self.matches(&lock(&state.config)) {
            Ok(())
        } else {
            Err(
                "Host settings changed or host was disabled. Retry with its current settings."
                    .into(),
            )
        }
    }

    fn key(&self, state: &LocalModelsState) -> Result<Option<String>> {
        let config = lock(&state.config);
        if !self.matches(&config) {
            return Err(
                "Host settings changed or host was disabled. Retry with its current settings."
                    .into(),
            );
        }
        Ok(self.host.key())
    }
}

struct HostRequest<'a> {
    state: &'a LocalModelsState,
    host_id: String,
    gate: Arc<RwLock<u64>>,
    epoch: u64,
    cancel: Arc<Cancellation>,
}

impl HostRequest<'_> {
    fn admit(&self) -> Result<RwLockReadGuard<'_, u64>> {
        let current = self.gate.read().unwrap_or_else(|error| error.into_inner());
        if *current != self.epoch || self.cancel.is_cancelled() || self.state.stopped.is_cancelled()
        {
            return Err(
                "Host settings changed or host was disabled. Retry with its current settings."
                    .into(),
            );
        }
        Ok(current)
    }

    async fn cancellable<T>(
        &self,
        future: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err("Host settings changed or host was disabled. Retry with its current settings.".into()),
            _ = self.state.stopped.cancelled() => Err("PandaCode is shutting down.".into()),
            result = self.admitted(future) => result,
        }
    }

    async fn admitted<T>(&self, future: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        let mut future = std::pin::pin!(future);
        // Publication and side effects performed by each poll are ordered with
        // revocation. Waiting on I/O or a renderer reply leaves the gate free.
        std::future::poll_fn(|cx| {
            let _admission = self.admit()?;
            future.as_mut().poll(cx)
        })
        .await
    }
}

impl Drop for HostRequest<'_> {
    fn drop(&mut self) {
        let mut active = lock(&self.state.active_turns);
        if let Some(requests) = active.get_mut(&self.host_id) {
            requests.retain(|other| !Arc::ptr_eq(other, &self.cancel));
            if requests.is_empty() {
                active.remove(&self.host_id);
            }
        }
    }
}

const RESIDENCY_HANDOFF_TTL: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunOutcome {
    Completed,
    Cancelled,
    Failed,
}

#[derive(Default)]
struct InferenceRuns {
    active: HashMap<String, LocalInferenceTelemetry>,
    host_epochs: HashMap<String, u64>,
    streams: HashMap<String, Arc<StreamTelemetry>>,
    order: HashMap<String, std::time::Instant>,
    last_completed: LocalInferenceTelemetry,
    recent_resident: HashMap<String, (Instant, LocalLoadedModel, u64)>,
}

#[derive(Default)]
struct InferenceView {
    telemetry: LocalInferenceTelemetry,
    stream: Option<Arc<StreamTelemetry>>,
    active: Vec<(LocalLoadedModel, u64)>,
    recent: Vec<(Instant, LocalLoadedModel, u64)>,
}

#[derive(Default)]
struct StreamTelemetry {
    last_token_at_ms: AtomicU64,
    generated_tokens: AtomicU64,
    first_token_delay_ms_plus_one: AtomicU64,
}

impl StreamTelemetry {
    fn apply(&self, telemetry: &mut LocalInferenceTelemetry) {
        telemetry.ttft_ms = self.first_token_delay_ms_plus_one.load(Ordering::Acquire).checked_sub(1);
        let ms = self.last_token_at_ms.load(Ordering::Acquire);
        telemetry.last_token_at_ms = (ms > 0).then_some(ms);
        if ms > 0 {
            telemetry.generated_tokens = self.generated_tokens.load(Ordering::Relaxed);
            if telemetry.status == LocalMonitorStatus::Prefilling {
                telemetry.status = LocalMonitorStatus::Generating;
            }
        }
    }
}

const HISTORY_ENDPOINTS: &str = "local-model-history";

fn history_endpoint_record(session: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}.json", Sha256::digest(session.as_bytes()))
}

fn endpoint_fingerprint(url: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(url.as_bytes()))
}

fn now_ms() -> u64 {
    crate::storage::now().try_into().unwrap_or_default()
}

fn optimistic_resident(run: &LocalInferenceTelemetry) -> Option<LocalLoadedModel> {
    if !matches!(
        run.status,
        LocalMonitorStatus::Loading
            | LocalMonitorStatus::Prefilling
            | LocalMonitorStatus::Generating
            | LocalMonitorStatus::ToolUse
    ) {
        return None;
    }
    let runtime = run.runtime?;
    if !matches!(runtime, LocalRuntime::Ollama | LocalRuntime::Mlx) {
        return None;
    }
    let id = run.model_key.as_ref()?;
    let (host, _) = id.split_once('/')?;
    Some(LocalLoadedModel {
        model_id: id.clone(),
        name: run.model_name.clone()?,
        runtime,
        host_id: host.into(),
        host_name: run.host_name.clone().unwrap_or_default(),
        memory_bytes: 0,
        vram_bytes: None,
        context_window: run.context_window,
        expires_at_ms: None,
        can_unload: run.can_unload,
    })
}

fn discovery_scope(scope: EndpointScope, probe_lan: bool) -> bool {
    scope == EndpointScope::Loopback || probe_lan && scope == EndpointScope::Lan
}

struct Operation<'a> {
    state: &'a LocalModelsState,
    model_id: String,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        lock(&self.state.operations).remove(&self.model_id);
    }
}

#[derive(Default)]
struct Cancellation {
    cancelled: AtomicBool,
    notify: Notify,
}

impl Cancellation {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    async fn cancelled(&self) {
        let notified = self.notify.notified();
        if !self.is_cancelled() {
            notified.await;
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) fn start_mlx_inventory(app: AppHandle, state: Arc<LocalModelsState>) {
    if hardware::mlx_supported() {
        tauri::async_runtime::spawn(async move {
            state.ensure_mlx_inventory_initialized().await;
            if state.take_mlx_inventory_change() {
                changed(&app, "inventory");
            }
        });
    }
}

pub(crate) fn shutdown(state: &LocalModelsState) {
    state.stopped.cancel();
    for download in lock(&state.downloads).values() {
        download.cancel.cancel();
    }
    if let Err(error) = state.mlx.shutdown() {
        eprintln!("{error}");
    }
}

mod service;
mod monitor_state;

mod discovery;
mod commands;
pub(crate) use commands::*;
mod response;
use response::ResponseLines;
