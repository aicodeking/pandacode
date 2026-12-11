//! Computer use settings: `computer-use.json` in the app data folder, loaded at setup (an
//! unreadable file fails closed) and saved one change at a time.
use super::{activity, approval, managed, Emit, STOPPED_SINCE};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Mutex, OnceLock},
};

pub(super) const SETTINGS_FILE: &str = "computer-use.json";
pub(super) const MAX_ALLOWED: usize = 200;
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AllowedApp {
    pub bundle_id: String,
    pub name: String,
    /// What "always" covers: view (snapshots) or act (also covers view). Entries saved
    /// before scopes existed, and patches without one, are act.
    #[serde(default)]
    pub scope: approval::Scope,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub enabled: bool,
    pub allow_terminals: bool,
    pub allow_screenshots: bool,
    /// Read leniently: an entry that does not parse (say, an unknown `scope`) is skipped and
    /// logged, the others kept.
    #[serde(deserialize_with = "lenient_apps")]
    pub allowed_apps: Vec<AllowedApp>,
    /// Start agent processes disclaimed (`disclaim`), off by default.
    pub isolate_agents: bool,
}

fn lenient_apps<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<AllowedApp>, D::Error> {
    let entries = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).map_err(|e| eprintln!("pandacode: skipped an always-allowed app in {SETTINGS_FILE}: {e}")).ok())
        .collect())
}
impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, allow_terminals: false, allow_screenshots: true, allowed_apps: Vec::new(), isolate_agents: false }
    }
}

/// `computer_set_settings({settings: {...}})`: the Tauri argument is named `settings`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsPatch {
    pub enabled: Option<bool>,
    pub allow_terminals: Option<bool>,
    pub allow_screenshots: Option<bool>,
    pub allowed_apps: Option<Vec<AllowedApp>>,
    pub isolate_agents: Option<bool>,
    /// One always-allowed app (bundle id) to remove, applied to the list as it is when the
    /// change runs (under `WRITES`), so an "always" answer saved meanwhile is kept.
    pub remove_app: Option<String>,
}

pub(super) struct Runtime {
    pub(super) root: PathBuf,
    pub(super) settings: Mutex<Settings>,
    /// Set when the file exists but could not be read (`read_settings`).
    pub(super) error: Mutex<Option<String>>,
}
pub(super) static RUNTIME: OnceLock<Runtime> = OnceLock::new();
/// Settings changes run one at a time, read-modify-write included.
pub(super) static WRITES: Mutex<()> = Mutex::new(());

pub fn setup(app_data: &Path) {
    let runtime = load(app_data);
    let _ = RUNTIME.set(runtime);
    managed::refresh();
}

/// The runtime for the settings saved in `root`, with isolation applied. A file that exists
/// but cannot be read fails closed (`fail_closed`).
pub(super) fn load(root: &Path) -> Runtime {
    let (settings, error) = match read_settings(&root.join(SETTINGS_FILE)) {
        Ok(settings) => (settings, None),
        Err(error) => {
            eprintln!("pandacode: {error}");
            (fail_closed(), Some(error))
        }
    };
    crate::disclaim::set_isolated(settings.isolate_agents);
    Runtime { root: root.to_path_buf(), settings: Mutex::new(settings), error: Mutex::new(error) }
}

/// The saved settings: defaults when there is no file, an error naming the file when it
/// exists but cannot be read or parsed.
pub(super) fn read_settings(path: &Path) -> Result<Settings, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(format!("Computer use settings ({}) could not be read: {e}. Fix or delete the file.", path.display())),
    };
    let invalid = |e: String| format!("Computer use settings ({}) are invalid: {e}. Fix or delete the file.", path.display());
    // serde would also take a JSON array as the struct's fields: only an object is a settings file.
    match serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| invalid(e.to_string()))? {
        object @ serde_json::Value::Object(_) => serde_json::from_value(object).map(loaded).map_err(|e| invalid(e.to_string())),
        _ => Err(invalid("not a JSON object".into())),
    }
}

/// Settings while the file is unreadable: computer use off, agents isolated.
pub(super) fn fail_closed() -> Settings {
    Settings { enabled: false, isolate_agents: true, ..Settings::default() }
}

/// Current settings; defaults (off) before setup, as in tests. Under the organization's
/// lock (`managed`) `enabled` reads false, so no harness is offered the tools, the stop
/// hotkey and tray item go, and a running call stops as turned off.
pub fn settings() -> Settings {
    let saved: Settings = RUNTIME.get().and_then(|r| r.settings.lock().ok().map(|s| s.clone())).unwrap_or_default();
    Settings { enabled: saved.enabled && !managed::locked(), ..saved }
}

/// The two switches the per-action checks read (`settings().enabled` and
/// `.allow_terminals`), read under the lock without cloning the app lists.
#[derive(Clone, Copy)]
pub struct Switches {
    pub enabled: bool,
    pub allow_terminals: bool,
}
pub fn switches() -> Switches {
    let saved = RUNTIME.get().map(|r| {
        let s = r.settings.lock().unwrap_or_else(|p| p.into_inner());
        (s.enabled, s.allow_terminals)
    });
    let (enabled, allow_terminals) = saved.unwrap_or((false, Settings::default().allow_terminals));
    Switches { enabled: enabled && !managed::locked(), allow_terminals }
}

/// `Refused: …` while the organization's lock is on.
pub(super) fn unmanaged() -> Result<(), String> {
    if managed::locked() { Err(activity::Failure::refused(managed::LOCKED).message) } else { Ok(()) }
}

/// Applies `change` to the current settings and saves the result, one change at a time.
/// Returns the settings before and after when something changed and was saved.
pub(super) fn update(change: impl FnOnce(&Settings) -> Result<Option<Settings>, String>) -> Result<Option<(Settings, Settings)>, String> {
    let _writing = writes();
    update_in(RUNTIME.get(), change)
}

pub(super) fn writes() -> std::sync::MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(|p| p.into_inner())
}

/// `update` without the writes lock: the caller holds it.
pub(super) fn update_in(runtime: Option<&Runtime>, change: impl FnOnce(&Settings) -> Result<Option<Settings>, String>) -> Result<Option<(Settings, Settings)>, String> {
    let runtime = runtime.ok_or("Computer use is unavailable.")?;
    recheck(runtime)?;
    let current = runtime.settings.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let Some(next) = change(&current)? else { return Ok(None) };
    let path = runtime.root.join(SETTINGS_FILE);
    let temp = runtime.root.join(format!("{SETTINGS_FILE}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string()).and_then(|bytes| write_private(&temp, &bytes).and_then(|()| std::fs::rename(&temp, &path)).map_err(|e| format!("Could not save computer use settings: {e}")));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written?;
    crate::disclaim::set_isolated(next.isolate_agents);
    *runtime.settings.lock().unwrap_or_else(|p| p.into_inner()) = next.clone();
    Ok(Some((current, next)))
}

/// Refuses to overwrite a file that could not be read; once the user fixed or deleted it, its
/// settings (or the defaults) replace the fail-closed ones.
pub(super) fn recheck(runtime: &Runtime) -> Result<(), String> {
    let mut error = runtime.error.lock().unwrap_or_else(|p| p.into_inner());
    if error.is_none() {
        return Ok(());
    }
    let settings = read_settings(&runtime.root.join(SETTINGS_FILE)).inspect_err(|e| *error = Some(e.clone()))?;
    crate::disclaim::set_isolated(settings.isolate_agents);
    *runtime.settings.lock().unwrap_or_else(|p| p.into_inner()) = settings;
    *error = None;
    Ok(())
}

/// Writes `bytes` to a new `path`, 0600 on Unix (as the activity log is).
pub(super) fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

/// Applies a Settings patch and saves it. Only once the save went through are the session
/// grants of removed or narrowed always-allowed apps revoked, and turning on clears the stop
/// latch. When this change turned computer use off, `off` runs (`turned_off`), still under
/// the writes lock, so a turn-on right after it cannot be undone by its stop; returns whether
/// it did.
pub(super) fn set_settings_in(runtime: Option<&Runtime>, patch: SettingsPatch, off: impl FnOnce()) -> Result<bool, String> {
    let _writing = writes();
    let Some((before, after)) = update_in(runtime, |current| apply(current, patch).map(Some))? else { return Ok(false) };
    revoke_narrowed(&before, &after);
    if !before.enabled && after.enabled {
        STOPPED_SINCE.store(false, Ordering::SeqCst);
    }
    let turned_off = before.enabled && !after.enabled;
    if turned_off {
        off();
    }
    Ok(turned_off)
}

/// A saved file validated as a save would be: invalid always-allowed entries and duplicates
/// are dropped and the list is capped at `MAX_ALLOWED`.
pub(super) fn loaded(saved: Settings) -> Settings {
    let mut seen = std::collections::HashSet::new();
    let allowed_apps = saved.allowed_apps.into_iter().filter(|a| valid_app(a) && seen.insert(a.bundle_id.clone())).take(MAX_ALLOWED).collect();
    Settings { allowed_apps, ..saved }
}

pub(super) fn valid_app(app: &AllowedApp) -> bool {
    valid_bundle(&app.bundle_id) && app.name.chars().count() <= 200
}

pub(super) fn valid_bundle(id: &str) -> bool {
    !id.is_empty() && id.len() <= 255 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The patch applied to `current`, validated.
pub fn apply(current: &Settings, patch: SettingsPatch) -> Result<Settings, String> {
    let mut next = current.clone();
    if let Some(enabled) = patch.enabled {
        next.enabled = enabled;
    }
    if let Some(allow) = patch.allow_terminals {
        next.allow_terminals = allow;
    }
    if let Some(allow) = patch.allow_screenshots {
        next.allow_screenshots = allow;
    }
    if let Some(isolate) = patch.isolate_agents {
        next.isolate_agents = isolate;
    }
    if let Some(apps) = patch.allowed_apps {
        if apps.len() > MAX_ALLOWED {
            return Err(format!("At most {MAX_ALLOWED} always-allowed apps."));
        }
        if let Some(bad) = apps.iter().find(|a| !valid_app(a)) {
            return Err(format!("Invalid app {:?}.", bad.bundle_id));
        }
        let mut seen = std::collections::HashSet::new();
        next.allowed_apps = apps.into_iter().filter(|a| seen.insert(a.bundle_id.clone())).collect();
    }
    if let Some(bundle) = patch.remove_app {
        if !valid_bundle(&bundle) {
            return Err(format!("Invalid app {bundle:?}."));
        }
        next.allowed_apps.retain(|a| a.bundle_id != bundle);
    }
    Ok(next)
}

/// Remember an app as always allowed for `scope` (approval answer "always"); an existing
/// view entry widens to act, never the other way.
pub fn allow_always(emit: &Emit, bundle_id: &str, name: &str, scope: approval::Scope) -> Result<(), String> {
    update(|current| always_allowed(current, bundle_id, name, scope))?;
    emit("computer-changed", serde_json::Value::Null);
    Ok(())
}

/// `current` with `bundle_id` always allowed for `scope`; None when it already is.
pub(super) fn always_allowed(current: &Settings, bundle_id: &str, name: &str, scope: approval::Scope) -> Result<Option<Settings>, String> {
    if current.allowed_apps.iter().any(|a| a.bundle_id == bundle_id && a.scope.covers(scope)) {
        return Ok(None);
    }
    let mut apps: Vec<AllowedApp> = current.allowed_apps.iter().filter(|a| a.bundle_id != bundle_id).cloned().collect();
    apps.push(AllowedApp { bundle_id: bundle_id.into(), name: name.into(), scope });
    apply(current, SettingsPatch { allowed_apps: Some(apps), ..Default::default() }).map(Some)
}

/// Apps whose always-allowed entry is gone in `after`, or narrowed from act to view.
pub(super) fn narrowed(before: &Settings, after: &Settings) -> Vec<String> {
    before
        .allowed_apps
        .iter()
        .filter(|was| !after.allowed_apps.iter().any(|now| now.bundle_id == was.bundle_id && now.scope.covers(was.scope)))
        .map(|was| was.bundle_id.clone())
        .collect()
}

/// The user removed or narrowed always-allowed apps in Settings: the session grants an
/// "always" answer made for them go too, so the next use asks again.
pub(super) fn revoke_narrowed(before: &Settings, after: &Settings) {
    for bundle in narrowed(before, after) {
        approval::revoke_sessions(&bundle);
    }
}
