use super::{hardware, lock, published_snapshot::Published, types::*, LocalModelsState, PublishedMonitorSnapshotState};
use crate::{secret_store, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{ipc::Channel, AppHandle, Emitter, Manager, State, WebviewWindow};
use tokio::sync::Notify;

const LABEL: &str = "local-monitor";
const FILE: &str = "local-monitor.json";
const SETTINGS: &str = "local monitor settings";
const UPDATE: &str = "local-monitor-changed";
const PREFERENCES: &str = "local-monitor-preferences-changed";

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
// Keep the snapshot inline to avoid an allocation on each monitor sample.
#[allow(clippy::large_enum_variant)]
pub enum LocalMonitorChannelEvent {
    Snapshot {
        snapshot: LocalMonitorSnapshot,
    },
    Preferences {
        preferences: LocalMonitorPreferences,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(default, rename_all = "camelCase")]
struct Disk {
    #[serde(flatten)]
    preferences: LocalMonitorPreferences,
    position: Option<Point>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Point {
    x: i32,
    y: i32,
}

pub(super) struct Monitor {
    disk: Mutex<Disk>,
    published: Published<PublishedMonitorSnapshotState>,
    started: AtomicBool,
    moves: AtomicU64,
    channel: Mutex<Option<Channel<LocalMonitorChannelEvent>>>,
    app: std::sync::OnceLock<AppHandle>,
    pub wake: Notify,
}

impl Monitor {
    pub fn new(dir: &Path) -> Self {
        let disk = secret_store::load(&dir.join(FILE), SETTINGS).unwrap_or_default();
        Self {
            disk: Mutex::new(disk),
            published: Published::new(PublishedMonitorSnapshotState {
                preferences: disk.preferences,
                ..Default::default()
            }),
            started: Default::default(),
            moves: Default::default(),
            channel: Default::default(),
            app: Default::default(),
            wake: Notify::new(),
        }
    }

    pub fn inference_finished(&self) {
        self.on_visible_completion(|| {
            if let Some(app) = self.app.get().cloned() {
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<Arc<LocalModelsState>>();
                    if let Ok(snapshot) = initialized_snapshot(&state).await {
                        publish_snapshot(&app, &state, snapshot);
                    }
                });
            }
        });
    }

    fn on_visible_completion(&self, publish: impl FnOnce()) {
        let prefs = self.preferences();
        if !prefs.enabled && !prefs.pinned {
            return;
        }
        self.wake.notify_one();
        publish();
    }

    pub fn app(&self) -> Option<&AppHandle> {
        self.app.get()
    }

    pub fn preferences(&self) -> LocalMonitorPreferences {
        self.published().preferences
    }

    pub(super) fn published(&self) -> Arc<PublishedMonitorSnapshotState> {
        self.published.load()
    }

    pub(super) fn update_published(&self, update: impl FnOnce(&mut PublishedMonitorSnapshotState)) {
        self.published.update(|current| {
            let mut next = current.clone();
            update(&mut next);
            next
        });
    }

    fn push(&self, event: LocalMonitorChannelEvent) {
        let channel = lock(&self.channel).clone();
        if let Some(channel) = channel {
            if channel.send(event).is_err() {
                let mut current = lock(&self.channel);
                if current
                    .as_ref()
                    .is_some_and(|current| current.id() == channel.id())
                {
                    *current = None;
                }
            }
        }
    }

    pub(super) fn change(
        &self,
        dir: &Path,
        patch: LocalMonitorPreferencesPatch,
    ) -> Result<LocalMonitorPreferences> {
        let mut disk = lock(&self.disk);
        let mut next = *disk;
        let prefs = &mut next.preferences;
        prefs.revision = prefs.revision.checked_add(1).ok_or("Monitor preferences revision exhausted.")?;
        if let Some(enabled) = patch.enabled {
            prefs.enabled = enabled;
        }
        if let Some(pinned) = patch.pinned {
            prefs.pinned = pinned;
        }
        if let Some(expanded) = patch.expanded {
            prefs.expanded = expanded;
        }
        if let Some(keep) = patch.keep_on_screen {
            prefs.keep_on_screen = keep;
        }
        secret_store::update(dir, FILE, SETTINGS, |_: Disk| next)?;
        *disk = next;
        self.update_published(|published| published.preferences = next.preferences);
        self.wake.notify_one();
        Ok(next.preferences)
    }
}

#[derive(Clone, Default)]
pub(super) struct HardwareCache {
    reading: Arc<Published<HardwareReading>>,
    refreshing: Arc<AtomicBool>,
    first_sample: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct HardwareReading {
    value: SystemHardware,
    sampled_at: Option<tokio::time::Instant>,
}

impl HardwareCache {
    async fn initialize(&self, sample: impl FnOnce() -> SystemHardware + Send + 'static) -> Result<()> {
        if self.reading.load().sampled_at.is_none() {
            let _initializing = self.first_sample.lock().await;
            if self.reading.load().sampled_at.is_none() {
                let value = crate::blocking(move || Ok(sample())).await?;
                self.reading.replace(HardwareReading {
                    value,
                    sampled_at: Some(tokio::time::Instant::now()),
                });
            }
        }
        Ok(())
    }

    fn read(&self, sample: impl FnOnce() -> SystemHardware + Send + 'static) -> SystemHardware {
        let reading = self.reading.load();
        let expired = |reading: &HardwareReading| {
            reading.sampled_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
        };
        if expired(&reading) && !self.refreshing.swap(true, Ordering::AcqRel) {
            if expired(&self.reading.load()) {
                let cache = self.clone();
                tokio::spawn(async move {
                    let result = tokio::task::spawn_blocking(sample).await;
                    cache.reading.replace(HardwareReading {
                        value: result.unwrap_or_else(|_| cache.reading.load().value.clone()),
                        sampled_at: Some(tokio::time::Instant::now()),
                    });
                    cache.refreshing.store(false, Ordering::Release);
                });
            } else {
                self.refreshing.store(false, Ordering::Release);
            }
        }
        reading.value.clone()
    }
}

async fn initialized_snapshot(state: &LocalModelsState) -> Result<LocalMonitorSnapshot> {
    let dir = state.dir.join("mlx-models");
    state.monitor_hardware.initialize(move || hardware::sample(&dir)).await?;
    Ok(snapshot(state))
}

pub(super) fn snapshot(state: &LocalModelsState) -> LocalMonitorSnapshot {
    let dir = state.dir.join("mlx-models");
    snapshot_with_hardware(state, move || hardware::sample(&dir))
}

fn snapshot_with_hardware(
    state: &LocalModelsState,
    sample: impl FnOnce() -> SystemHardware + Send + 'static,
) -> LocalMonitorSnapshot {
    let hardware = state.monitor_hardware.read(sample);
    let telemetry = state.displayed_telemetry();
    let published = state.monitor.published();
    let catalog = &published.catalog;
    let loaded = state.resident_models(catalog);
    let hosts = catalog.host_infos(&loaded);
    let refresh_note = match (
        published.refresh_note.clone(),
        catalog.residency_note.clone(),
    ) {
        (Some(timeout), Some(residency)) => Some(format!("{timeout}. {residency}")),
        (timeout, residency) => timeout.or(residency),
    };
    LocalMonitorSnapshot {
        hardware,
        refresh_incomplete: refresh_note.is_some(),
        refresh_note,
        telemetry,
        hosts,
        loaded_models: loaded,
        preferences: published.preferences,
        preferences_revision: published.preferences.revision,
        updated_at_ms: crate::storage::now(),
        last_checked_at_ms: Some(state.last_checked_at_ms.load(Ordering::Relaxed))
            .filter(|&ms| ms > 0),
    }
}

#[tokio::test]
async fn initial_monitor_snapshot_has_real_hardware() {
    let dir = super::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let snapshot = initialized_snapshot(&state).await.unwrap();
    assert!(snapshot.hardware.total_ram_bytes > 0);
    assert!(!snapshot.hardware.cpu_name.is_empty());
}

#[cfg(test)]
#[test]
fn published_monitor_snapshot_does_not_take_config_or_managed_mlx_locks() {
    let dir = super::tests::Temp::new();
    let state = Arc::new(LocalModelsState::new(dir.0.clone()).unwrap());
    let (send, receive) = std::sync::mpsc::channel();
    let config = lock(&state.config);
    let worker = state.clone();
    let (thread, result) = {
        let mut outcome = None;
        state.mlx.with_managed_lock(|| {
            let thread = std::thread::spawn(move || {
                worker.monitor_hardware.reading.replace(HardwareReading {
                    sampled_at: Some(tokio::time::Instant::now()),
                    ..Default::default()
                });
                let snapshot = snapshot_with_hardware(&worker, SystemHardware::default);
                let models = super::catalog::models(&worker, &snapshot.hardware);
                send.send((snapshot.hosts.len(), models.len())).unwrap();
            });
            outcome = Some((thread, receive.recv_timeout(Duration::from_millis(500))));
        });
        outcome.unwrap()
    };
    drop(config);
    thread.join().unwrap();
    let (hosts, models) = result.unwrap();
    assert!(hosts > 0 && models > 0);
}

#[tokio::test]
async fn monitor_preferences_revision_is_monotonic_and_matches_every_snapshot() {
    let dir = super::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    for (index, patch) in [
        LocalMonitorPreferencesPatch { enabled: Some(true), ..Default::default() },
        LocalMonitorPreferencesPatch { pinned: Some(true), ..Default::default() },
        LocalMonitorPreferencesPatch { expanded: Some(true), ..Default::default() },
        LocalMonitorPreferencesPatch { pinned: Some(false), ..Default::default() },
    ].into_iter().enumerate() {
        let preferences = state.monitor.change(&state.dir, patch).unwrap();
        let snapshot = snapshot_with_hardware(&state, SystemHardware::default);
        assert_eq!(preferences.revision, index as u64 + 1);
        assert_eq!(snapshot.preferences_revision, preferences.revision);
        assert_eq!(snapshot.preferences, preferences);
    }
    let restored = Monitor::new(&dir.0);
    assert_eq!(restored.preferences().revision, 4);
}

#[cfg(test)]
#[test]
fn completion_skips_hardware_sampling_and_publication_when_monitor_is_off() {
    let dir = super::tests::Temp::new();
    let monitor = Monitor::new(&dir.0);
    for (enabled, pinned) in [(false, false), (true, false), (false, true)] {
        monitor.update_published(|published| {
            published.preferences = LocalMonitorPreferences {
                enabled,
                pinned,
                ..Default::default()
            };
        });
        let mut sampled_and_published = false;
        monitor.on_visible_completion(|| sampled_and_published = true);
        assert_eq!(sampled_and_published, enabled || pinned);
    }
}

fn publish_snapshot(app: &AppHandle, state: &LocalModelsState, snapshot: LocalMonitorSnapshot) {
    let _ = app.emit_to("main", UPDATE, &snapshot);
    state
        .monitor
        .push(LocalMonitorChannelEvent::Snapshot { snapshot });
}

fn start_sampler(app: &AppHandle, state: Arc<LocalModelsState>) {
    if state.monitor.started.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = state.monitor.app.set(app.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let prefs = state.monitor.preferences();
            if !prefs.enabled && !prefs.pinned {
                tokio::select! {
                    _ = state.stopped.cancelled() => break,
                    _ = state.monitor.wake.notified() => continue,
                }
            }
            let active = matches!(
                state.displayed_telemetry().status,
                LocalMonitorStatus::Loading
                    | LocalMonitorStatus::Prefilling
                    | LocalMonitorStatus::Generating
                    | LocalMonitorStatus::ToolUse
            );
            state.mlx.refresh_status();
            if let Ok(snapshot) = initialized_snapshot(&state).await {
                publish_snapshot(&app, &state, snapshot);
            }
            let gap = if active {
                Duration::from_millis(250)
            } else {
                Duration::from_secs(2)
            };
            let elapsed = tokio::time::sleep(gap);
            tokio::pin!(elapsed);
            // Coalesce notifications when streaming; when idle, render the first change promptly.
            if active {
                tokio::select! {
                    _ = state.stopped.cancelled() => break,
                    _ = &mut elapsed => {},
                }
            } else {
                tokio::select! {
                    _ = state.stopped.cancelled() => break,
                    _ = state.monitor.wake.notified() => {},
                    _ = &mut elapsed => {},
                }
            }
        }
    });
}

pub(crate) fn restore_monitor_if_pinned(app: &AppHandle) -> Result<()> {
    let state = app.state::<Arc<LocalModelsState>>().inner().clone();
    start_sampler(app, state.clone());
    if state.monitor.preferences().pinned {
        let handle = app.clone();
        app.run_on_main_thread(move || {
            if let Err(error) = sync_window(&handle) {
                eprintln!("Could not restore the local monitor: {error}");
            }
        })
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn size(expanded: bool) -> tauri::LogicalSize<f64> {
    if expanded {
        tauri::LogicalSize::new(364.0, 460.0)
    } else {
        tauri::LogicalSize::new(288.0, 64.0)
    }
}

fn sync_window(app: &AppHandle) -> Result<()> {
    let state = app.state::<Arc<LocalModelsState>>();
    let disk = *lock(&state.monitor.disk);
    if !disk.preferences.pinned {
        lock(&state.monitor.channel).take();
        if let Some(window) = app.get_webview_window(LABEL) {
            window.destroy().map_err(|error| error.to_string())?;
        }
        return Ok(());
    }
    let size = size(disk.preferences.expanded);
    if let Some(window) = app.get_webview_window(LABEL) {
        window.set_size(size).map_err(|error| error.to_string())?;
        clamp_window(app, &window, disk.preferences.keep_on_screen)?;
        return window.show().map_err(|error| error.to_string());
    }
    let window = tauri::WebviewWindowBuilder::new(
        app,
        LABEL,
        tauri::WebviewUrl::App("local-monitor.html".into()),
    )
    .title("Local model monitor")
    .inner_size(size.width, size.height)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .on_navigation(|url| {
        let local = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
            || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"))
            || (cfg!(debug_assertions)
                && url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.port() == Some(1420));
        local && matches!(url.path(), "/local-monitor.html" | "/")
    })
    .build()
    .map_err(|error| error.to_string())?;
    crate::appearance::setup(&window)?;
    if let Some(point) = disk.position {
        window
            .set_position(tauri::PhysicalPosition::new(point.x, point.y))
            .map_err(|error| error.to_string())?;
    }
    clamp_window(app, &window, disk.preferences.keep_on_screen)?;
    let app_handle = app.clone();
    let moved_window = window.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            lock(&app_handle.state::<Arc<LocalModelsState>>().monitor.channel).take();
        }
        if let tauri::WindowEvent::Moved(position) = event {
            let state = app_handle.state::<Arc<LocalModelsState>>();
            lock(&state.monitor.disk).position = Some(Point {
                x: position.x,
                y: position.y,
            });
            let version = state.monitor.moves.fetch_add(1, Ordering::AcqRel) + 1;
            let app = app_handle.clone();
            let window = moved_window.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let state = app.state::<Arc<LocalModelsState>>();
                if state.monitor.moves.load(Ordering::Acquire) != version {
                    return;
                }
                // Keep the lock through persistence so a newer preference write always wins.
                let disk = lock(&state.monitor.disk);
                let _ = secret_store::update(&state.dir, FILE, SETTINGS, |_: Disk| *disk);
                let keep = disk.preferences.keep_on_screen;
                drop(disk);
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if handle.get_webview_window(LABEL).is_some() {
                        let _ = clamp_window(&handle, &window, keep);
                    }
                });
            });
        }
    });
    window.show().map_err(|error| error.to_string())
}

fn clamp_window(app: &AppHandle, window: &WebviewWindow, keep: bool) -> Result<()> {
    if !keep {
        return Ok(());
    }
    let position = window.outer_position().map_err(|error| error.to_string())?;
    let size = window.outer_size().map_err(|error| error.to_string())?;
    let monitor = app
        .monitor_from_point(
            f64::from(position.x) + f64::from(size.width) / 2.0,
            f64::from(position.y) + f64::from(size.height) / 2.0,
        )
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let x = position.x.clamp(
            area.position.x,
            area.position
                .x
                .saturating_add(area.size.width.saturating_sub(size.width) as i32),
        );
        let y = position.y.clamp(
            area.position.y,
            area.position
                .y
                .saturating_add(area.size.height.saturating_sub(size.height) as i32),
        );
        if position.x != x || position.y != y {
            window
                .set_position(tauri::PhysicalPosition::new(x, y))
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

async fn main_thread<T: Send + 'static>(
    app: &AppHandle,
    callback: impl FnOnce(&AppHandle) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(callback(&handle));
    })
    .map_err(|error| error.to_string())?;
    receive.await.map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn local_monitor_snapshot(
    state: State<'_, Arc<LocalModelsState>>,
) -> Result<LocalMonitorSnapshot> {
    initialized_snapshot(&state).await
}

#[tauri::command]
pub async fn local_monitor_subscribe(
    window: WebviewWindow,
    state: State<'_, Arc<LocalModelsState>>,
    on_event: Channel<LocalMonitorChannelEvent>,
) -> Result<()> {
    if window.label() != LABEL {
        return Err("This channel belongs to the detached Local Models monitor.".into());
    }
    let snapshot = initialized_snapshot(&state).await?;
    on_event
        .send(LocalMonitorChannelEvent::Snapshot { snapshot })
        .map_err(|error| error.to_string())?;
    *lock(&state.monitor.channel) = Some(on_event);
    Ok(())
}

#[tauri::command]
pub async fn local_monitor_refresh(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    let timed_out = state
        .inner()
        .refresh_discovery(&app, true, None, Some(deadline))
        .await?;
    let note = refresh_note(timed_out);
    state
        .monitor
        .update_published(|published| published.refresh_note.clone_from(&note));
    publish_snapshot(&app, &state, initialized_snapshot(&state).await?);
    Ok(())
}

pub(super) fn refresh_note(timed_out: usize) -> Option<String> {
    match timed_out {
        0 => None,
        1 => Some("Timed out waiting for 1 slow host".into()),
        n => Some(format!("Timed out waiting for {n} slow hosts")),
    }
}

#[tauri::command]
pub fn local_monitor_preferences(
    state: State<'_, Arc<LocalModelsState>>,
) -> LocalMonitorPreferences {
    state.monitor.preferences()
}

async fn change(
    app: AppHandle,
    state: &Arc<LocalModelsState>,
    patch: LocalMonitorPreferencesPatch,
) -> Result<LocalMonitorPreferences> {
    let preferences = state.monitor.change(&state.dir, patch)?;
    start_sampler(&app, state.clone());
    let _ = app.emit_to("main", PREFERENCES, preferences);
    state
        .monitor
        .push(LocalMonitorChannelEvent::Preferences { preferences });
    main_thread(&app, sync_window).await?;
    Ok(preferences)
}

#[tauri::command]
pub async fn local_monitor_save_preferences(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    preferences: LocalMonitorPreferencesPatch,
) -> Result<LocalMonitorPreferences> {
    change(app, &state, preferences).await
}

#[tauri::command]
pub async fn local_monitor_pin(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    pinned: Option<bool>,
) -> Result<LocalMonitorPreferences> {
    change(
        app,
        &state,
        LocalMonitorPreferencesPatch {
            pinned: Some(pinned.unwrap_or(true)),
            ..Default::default()
        },
    )
    .await
}

#[tauri::command]
pub async fn local_monitor_unpin(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
) -> Result<LocalMonitorPreferences> {
    change(
        app,
        &state,
        LocalMonitorPreferencesPatch {
            pinned: Some(false),
            ..Default::default()
        },
    )
    .await
}

#[tauri::command]
pub async fn local_monitor_set_expanded(
    app: AppHandle,
    state: State<'_, Arc<LocalModelsState>>,
    expanded: bool,
) -> Result<LocalMonitorPreferences> {
    change(
        app,
        &state,
        LocalMonitorPreferencesPatch {
            expanded: Some(expanded),
            ..Default::default()
        },
    )
    .await
}

#[tauri::command]
pub async fn local_monitor_open_settings(app: AppHandle) -> Result<()> {
    main_thread(&app, |app| {
        let main = app
            .get_webview_window("main")
            .ok_or("Workspace window is unavailable.")?;
        main.show().map_err(|error| error.to_string())?;
        main.set_focus().map_err(|error| error.to_string())?;
        main.emit("local-monitor-open-settings", serde_json::json!({}))
            .map_err(|error| error.to_string())
    })
    .await
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn rapid_telemetry_publications_share_hardware_until_two_seconds_have_elapsed() {
    let dir = super::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    state.monitor_hardware.reading.replace(HardwareReading {
        value: SystemHardware { available_ram_bytes: 1, ..Default::default() },
        sampled_at: Some(tokio::time::Instant::now()),
    });
    for tick in 0..8 {
        state.publish_telemetry(
            "test",
            LocalInferenceTelemetry {
                generated_tokens: tick,
                ..Default::default()
            },
        );
        let (launched, launch) = std::sync::mpsc::channel::<()>();
        let snapshot = snapshot_with_hardware(&state, move || {
            let _launched = launched;
            SystemHardware::default()
        });
        assert_eq!(snapshot.last_checked_at_ms, None);
        assert_eq!(snapshot.telemetry.generated_tokens, tick);
        assert_eq!(snapshot.hardware.available_ram_bytes, 1);
        assert!(matches!(
            launch.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ));
        tokio::time::advance(Duration::from_millis(250)).await;
    }
    let (launched, launch) = tokio::sync::oneshot::channel();
    let snapshot = snapshot_with_hardware(&state, move || {
        let _ = launched.send(());
        SystemHardware::default()
    });
    assert_eq!(snapshot.hardware.available_ram_bytes, 1);
    launch.await.unwrap();
}

#[cfg(test)]
#[tokio::test]
async fn slow_hardware_refresh_does_not_delay_telemetry_or_start_another_probe() {
    let dir = super::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let (started, running) = tokio::sync::oneshot::channel();
    let (finish, unblock) = std::sync::mpsc::channel();
    let cache = &state.monitor_hardware;
    cache.reading.replace(HardwareReading {
        value: SystemHardware { total_ram_bytes: 1024, ..Default::default() },
        sampled_at: None,
    });
    let first = snapshot_with_hardware(&state, move || {
        started.send(()).unwrap();
        unblock.recv().unwrap();
        SystemHardware {
            total_ram_bytes: 2048,
            ..Default::default()
        }
    });
    assert_eq!(first.hardware.total_ram_bytes, 1024);
    running.await.unwrap();
    state.publish_telemetry(
        "streaming",
        LocalInferenceTelemetry {
            generated_tokens: 11,
            status: LocalMonitorStatus::Generating,
            ..Default::default()
        },
    );
    let (extra, unexpected) = std::sync::mpsc::channel();
    let next = snapshot_with_hardware(&state, move || {
        extra.send(()).unwrap();
        SystemHardware::default()
    });
    finish.send(()).unwrap();
    assert_eq!(next.telemetry.generated_tokens, 11);
    assert_eq!(next.hardware.total_ram_bytes, 1024);
    assert!(matches!(
        unexpected.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    tokio::time::timeout(Duration::from_secs(2), async {
        while cache.refreshing.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        snapshot_with_hardware(&state, SystemHardware::default)
            .hardware
            .total_ram_bytes,
        2048
    );
}
