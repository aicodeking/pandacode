//! Computer use on the host Mac for agents of every harness: an in-process Accessibility
//! tree with short refs and diffs, background input, window screenshots and app control.
//! Off by default; with the Settings toggle off the agent tools are not listed at all.
//! See docs/computer-use.md.
// Elsewhere only the catalog and settings are reachable; the tools are never attached.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub mod actions;
pub mod activity;
pub mod approval;
pub mod commands;
pub mod cursor;
#[cfg(test)]
mod evals;
pub mod focus;
pub mod handoff;
pub mod lease;
#[cfg(target_os = "macos")]
pub mod mac;
pub mod managed;
pub mod policy;
mod settings;
pub mod takeover;
#[cfg(target_os = "macos")]
mod run;
pub mod tools;
pub mod tree;

pub use settings::*;

use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::Emitter;

pub const STOP_HINT: &str = "Control+Option+Command+Escape stops all computer actions.";
const HOTKEY_LABEL: &str = "⌃⌥⌘⎋";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hotkey {
    pub registered: bool,
    pub label: &'static str,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub supported: bool,
    pub enabled: bool,
    pub accessibility: bool,
    pub screen_recording: bool,
    pub allow_terminals: bool,
    pub allow_screenshots: bool,
    pub allowed_apps: Vec<AllowedApp>,
    pub isolate_agents: bool,
    /// Agents, harness consoles and the run script start isolated now (`disclaim::active`).
    pub isolation_active: bool,
    /// Computer use is on (macOS), so runs nobody at this Mac started launch isolated
    /// (`disclaim::forced`) and can't reach ~/Documents, ~/Desktop or ~/Downloads.
    pub forced_isolation: bool,
    pub hotkey: Hotkey,
    /// The user stopped computer use since it was last turned on: "always" skips no prompt.
    pub stopped_since: bool,
    /// [{app, agent}]: the act batches and app actions running now (the `computer-busy`
    /// chip's state, for a window that loads after the event).
    pub busy: Vec<serde_json::Value>,
    /// The names of the apps the user took over and holds until Hand back (`takeover`),
    /// empty when none: a window that reloads restores its Hand back from it.
    pub held: Vec<String>,
    /// The `computer-approval` and `computer-handoff` payloads still waiting for the user: a
    /// window that loads after the event shows them.
    pub approvals: Vec<serde_json::Value>,
    pub handoffs: Vec<serde_json::Value>,
    /// The organization turned computer use off (`managed`): `enabled` is false and the
    /// switch cannot turn it on.
    pub managed: bool,
    /// Why the settings file could not be read (it exists but is unreadable or invalid):
    /// computer use is off, isolation on, and saves refuse until the file is fixed or deleted.
    pub settings_error: Option<String>,
}

/// Bumped by the stop hotkey; a batch that started under another value stops.
static STOP: AtomicU64 = AtomicU64::new(0);
/// Set by every stop: until computer use is turned on again (or the app restarts), "always"
/// grants no longer skip the prompt (the stop clears the task grants), so a turn that starts
/// after a stop (a team worker, the architect's next turn, a queued message) asks first. Not cleared by a send:
/// the composer, the queue, /btw and the overlay all start turns through `send_message`,
/// so a composer send cannot be told from the others.
pub(crate) static STOPPED_SINCE: AtomicBool = AtomicBool::new(false);
/// Whether the stop hotkey is registered (set by `sync_stop_hotkey`).
static HOTKEY: AtomicBool = AtomicBool::new(false);
/// Sends a window event; an `AppHandle` in the app, a recorder in tests.
/// Agent or app text as a prompt shows it: control, bidi and zero-width characters become
/// spaces, runs of whitespace one space, trimmed, at most `max` characters; `None` when
/// nothing is left. Used for the purpose, the app name and the handoff reason.
pub fn shown_text(text: &str, max: usize) -> Option<String> {
    let spoof = |c: char| c.is_control() || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}');
    let clean: String = text.chars().map(|c| if spoof(c) { ' ' } else { c }).collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = words.chars().take(max).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

pub type Emit = std::sync::Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

pub fn emitter(app: &tauri::AppHandle) -> Emit {
    let app = app.clone();
    std::sync::Arc::new(move |event, payload| {
        let _ = app.emit(event, payload);
    })
}

/// Milliseconds since the Unix epoch `wait` from now (an event's `expiresAt`).
pub fn expires_at(wait: std::time::Duration) -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) + wait.as_millis() as u64
}

/// Computer use was just turned off: stop every batch, deny every open approval, end every
/// handoff as not done and forget the session grants.
fn turned_off(emit: &Emit) {
    stop_all();
    approval::deny_all(emit);
    approval::clear_sessions();
    handoff::end_all(emit);
}

pub fn stop_generation() -> u64 {
    STOP.load(Ordering::SeqCst)
}
/// Stops every batch, latches `STOPPED_SINCE`, forgets the task grants made before the stop
/// (one the user gives after it is honored) and every session's snapshots (`mac::forget_all`).
pub fn stop_all() {
    STOP.fetch_add(1, Ordering::SeqCst);
    STOPPED_SINCE.store(true, Ordering::SeqCst);
    approval::clear_sessions();
    // Not in tests: other tests' snapshots run in parallel and would lose their refs.
    #[cfg(all(target_os = "macos", not(test)))]
    mac::forget_all();
    cursor::hide();
}

/// Forgets one session's snapshots (refs, trees): its thread was deleted. No-op off macOS.
pub(crate) fn forget_session(session_id: &str) {
    #[cfg(target_os = "macos")]
    mac::forget_session(session_id);
    #[cfg(not(target_os = "macos"))]
    let _ = session_id;
}

/// Whether the user stopped computer use since it was last turned on (`STOPPED_SINCE`).
pub fn stopped_since_enabled() -> bool {
    STOPPED_SINCE.load(Ordering::SeqCst)
}

/// The user stopped computer actions (the stop hotkey or the menu bar item): stops every
/// batch and tells the window (`computer-stopped` for its toast, then a status refresh).
/// Turning computer use off stops too, but through `turned_off`, without this event.
pub fn user_stop(app: &tauri::AppHandle) {
    stop_all();
    let _ = app.emit("computer-stopped", ());
    let _ = app.emit("computer-changed", ());
}

/// Where the agent is about to point, in screen points (top-left origin): moves the agent
/// cursor overlay there. It hides early once `stopped` (the task's stop flag) is set.
pub fn agent_point(app: &tauri::AppHandle, session_id: &str, stopped: &std::sync::Arc<AtomicBool>, x: f64, y: f64) {
    cursor::point(app, session_id, stopped, x, y);
}

pub fn status() -> Status {
    let settings = settings();
    #[cfg(target_os = "macos")]
    let (accessibility, screen_recording) = (mac::ax::trusted(false), mac::capture::allowed());
    #[cfg(not(target_os = "macos"))]
    let (accessibility, screen_recording) = (false, false);
    Status {
        supported: cfg!(target_os = "macos"),
        enabled: settings.enabled,
        accessibility,
        screen_recording,
        allow_terminals: settings.allow_terminals,
        allow_screenshots: settings.allow_screenshots,
        allowed_apps: settings.allowed_apps,
        isolate_agents: settings.isolate_agents,
        isolation_active: crate::disclaim::active(),
        forced_isolation: crate::disclaim::forced(true),
        hotkey: Hotkey { registered: HOTKEY.load(Ordering::SeqCst), label: HOTKEY_LABEL },
        stopped_since: stopped_since_enabled(),
        #[cfg(target_os = "macos")]
        busy: run::busy_now(),
        #[cfg(not(target_os = "macos"))]
        busy: Vec::new(),
        held: takeover::held_names(),
        approvals: approval::shown(),
        handoffs: handoff::shown(),
        managed: managed::locked(),
        settings_error: RUNTIME.get().and_then(|r| r.error.lock().unwrap_or_else(|p| p.into_inner()).clone()),
    }
}

/// The stop hotkey is held only while computer use is on.
#[cfg(target_os = "macos")]
pub fn sync_stop_hotkey(app: &tauri::AppHandle) {
    use tauri::Manager;
    use tauri_plugin_global_shortcut::{Code, GlobalShortcut, Modifiers, Shortcut, ShortcutState};
    let Some(shortcuts) = app.try_state::<GlobalShortcut<tauri::Wry>>() else { return };
    let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER), Code::Escape);
    let registered = shortcuts.is_registered(shortcut);
    let result = match (settings().enabled, registered) {
        (true, false) => shortcuts.on_shortcut(shortcut, |app, _, event| {
            if event.state() == ShortcutState::Pressed {
                user_stop(app);
            }
        }),
        (false, true) => shortcuts.unregister(shortcut),
        _ => Ok(()),
    };
    if let Err(error) = result {
        eprintln!("Computer use stop hotkey: {error}");
    }
    HOTKEY.store(shortcuts.is_registered(shortcut), Ordering::SeqCst);
}
#[cfg(not(target_os = "macos"))]
pub fn sync_stop_hotkey(_app: &tauri::AppHandle) {}

/// Tests that touch the process-wide pending approvals and handoffs run one at a time.
#[cfg(test)]
pub(crate) static PENDING_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::{path::PathBuf, sync::Mutex};

    #[test]
    fn settings_default_off_and_patches_validate() {
        assert!(!settings().enabled, "off before setup and by default");
        assert!(!switches().enabled && !switches().allow_terminals, "the cheap read agrees");
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap(), Settings::default());
        assert!(!Settings::default().isolate_agents, "agents are not isolated unless the user opts in");
        let isolated = apply(&Settings::default(), serde_json::from_str(r#"{"isolateAgents":true}"#).unwrap()).unwrap();
        let saved = serde_json::to_value(&isolated).unwrap();
        assert_eq!(saved["isolateAgents"], true);
        assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), isolated, "the flag round-trips");
        let on = apply(&Settings::default(), SettingsPatch { enabled: Some(true), ..Default::default() }).unwrap();
        assert!(on.enabled && !on.allow_terminals);
        let app = |id: &str| AllowedApp { bundle_id: id.into(), name: "X".into(), scope: approval::Scope::Act };
        let deduped = apply(&on, SettingsPatch { allowed_apps: Some(vec![app("com.apple.TextEdit"), app("com.apple.TextEdit")]), ..Default::default() }).unwrap();
        assert_eq!(deduped.allowed_apps.len(), 1);
        assert!(deduped.enabled, "untouched fields stay");
        assert!(apply(&on, SettingsPatch { allowed_apps: Some(vec![app("bad id;rm")]), ..Default::default() }).is_err());
        assert!(apply(&on, SettingsPatch { allowed_apps: Some((0..201).map(|i| app(&format!("a.b{i}"))).collect()), ..Default::default() }).is_err());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"bogus":1}"#).is_err());
        let wire = serde_json::to_value(&deduped).unwrap();
        assert_eq!(wire["allowedApps"][0]["bundleId"], "com.apple.TextEdit");
        assert_eq!(wire["allowTerminals"], false);
        assert_eq!(wire["allowScreenshots"], true, "screenshots default on");
        assert!(serde_json::from_str::<Settings>(r#"{"enabled":true}"#).unwrap().allow_screenshots, "old files keep screenshots on");
        assert_eq!(wire["allowedApps"][0]["scope"], "act");
    }

    #[test]
    fn a_loaded_file_is_validated_like_a_save() {
        let app = |id: &str| AllowedApp { bundle_id: id.into(), name: "X".into(), scope: approval::Scope::Act };
        let mut apps = vec![app("bad id;rm"), app("com.apple.Notes"), app("com.apple.Notes"), app(""), AllowedApp { name: "n".repeat(201), ..app("com.long.Name") }];
        apps.extend((0..300).map(|i| app(&format!("a.b{i}"))));
        let file = serde_json::to_vec(&Settings { enabled: true, isolate_agents: true, allowed_apps: apps, ..Settings::default() }).unwrap();
        let read: Settings = serde_json::from_slice(&file).unwrap();
        let checked = loaded(read);
        assert_eq!(checked.allowed_apps.len(), MAX_ALLOWED);
        assert_eq!(checked.allowed_apps[0].bundle_id, "com.apple.Notes", "invalid entries and duplicates dropped");
        assert!(checked.allowed_apps.iter().all(valid_app));
        assert!(checked.enabled && checked.isolate_agents, "other fields kept");
        let patch = SettingsPatch { allowed_apps: Some(checked.allowed_apps.clone()), ..Default::default() };
        assert_eq!(apply(&checked, patch).unwrap(), checked, "what loads would also save");
    }

    #[test]
    fn always_grants_keep_their_scope_and_old_entries_act() {
        use approval::Scope;
        let old: Settings = serde_json::from_str(r#"{"allowedApps":[{"bundleId":"com.apple.Notes","name":"Notes"}]}"#).unwrap();
        assert_eq!(old.allowed_apps[0].scope, Scope::Act, "entries saved before scopes act");
        assert!(always_allowed(&old, "com.apple.Notes", "Notes", Scope::View).unwrap().is_none(), "act covers view");
        let viewed = always_allowed(&Settings::default(), "com.apple.Maps", "Maps", Scope::View).unwrap().unwrap();
        assert_eq!(viewed.allowed_apps[0].scope, Scope::View);
        assert!(always_allowed(&viewed, "com.apple.Maps", "Maps", Scope::View).unwrap().is_none());
        let widened = always_allowed(&viewed, "com.apple.Maps", "Maps", Scope::Act).unwrap().unwrap();
        assert_eq!((widened.allowed_apps.len(), widened.allowed_apps[0].scope), (1, Scope::Act), "view widens to act in place");
        let patch: SettingsPatch = serde_json::from_str(r#"{"allowedApps":[{"bundleId":"com.apple.Maps","name":"Maps","scope":"view"}]}"#).unwrap();
        assert_eq!(apply(&Settings::default(), patch).unwrap().allowed_apps[0].scope, Scope::View, "the window can keep a view entry");
    }

    /// Tauri reads each command argument by name from the invoke payload.
    #[test]
    fn set_settings_payload_is_nested_under_settings() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct Args {
            settings: SettingsPatch,
        }
        let args: Args = serde_json::from_str(r#"{"settings":{"enabled":true,"allowScreenshots":false,"allowedApps":[{"bundleId":"com.apple.TextEdit","name":"TextEdit"}]}}"#).unwrap();
        let next = apply(&Settings::default(), args.settings).unwrap();
        assert!(next.enabled && !next.allow_screenshots && next.allowed_apps.len() == 1);
        assert!(serde_json::from_str::<Args>(r#"{"enabled":true}"#).is_err(), "a flat payload is not accepted");
        let status = serde_json::to_value(status()).unwrap();
        assert_eq!(status["hotkey"]["label"], "⌃⌥⌘⎋");
        assert!(status["hotkey"]["registered"].is_boolean() && status["allowScreenshots"].is_boolean() && status["stoppedSince"].is_boolean());
        assert_eq!(status["managed"], false, "no managed setting in tests: unchanged");
        assert!(unmanaged().is_ok());
    }


    pub(crate) type Events = std::sync::Arc<Mutex<Vec<(String, serde_json::Value)>>>;

    /// Recorded window events.
    pub(crate) fn recorder() -> (Emit, Events) {
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        (std::sync::Arc::new(move |event: &str, payload| sink.lock().unwrap().push((event.to_string(), payload))), events)
    }

    #[tokio::test]
    async fn turning_off_stops_and_resolves_every_wait() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let (id, mut approval, _, _) = approval::join_for_test("off-test", "com.apple.TextEdit", "TextEdit", &emit);
        let mut handoff = handoff::waiting_for_test("off-handoff");
        approval::grant_for_test("off-grant", "com.apple.Notes");
        let before = stop_generation();
        turned_off(&emit);
        assert!(stop_generation() > before, "in-flight batches stop");
        assert!(approval.try_recv().is_err(), "the prompt is closed unanswered: a stop, not the user's deny");
        assert_eq!(approval::wait_for(&mut handoff, std::time::Duration::from_secs(1), || false).await, approval::Outcome::Stopped, "the handoff ends as stopped, not as the user not finishing");
        assert!(!approval::granted_for_test("off-grant", "com.apple.Notes"), "session grants are forgotten");
        let events = events.lock().unwrap();
        assert!(events.contains(&("computer-approval-done".into(), serde_json::json!({"id": id}))), "{events:?}");
        assert!(events.contains(&("computer-handoff-done".into(), serde_json::json!({"id": "off-handoff"}))), "{events:?}");
        assert!(serde_json::from_value::<u64>(serde_json::json!(expires_at(std::time::Duration::from_secs(120)))).unwrap() > 1_700_000_000_000);
    }

    #[tokio::test]
    async fn removing_an_always_app_revokes_its_session_grant() {
        let _serial = PENDING_TESTS.lock().await;
        let app = |id: &str, scope| AllowedApp { bundle_id: id.into(), name: "X".into(), scope };
        let before = Settings { allowed_apps: vec![app("com.apple.Notes", approval::Scope::Act), app("com.apple.Maps", approval::Scope::Act), app("com.apple.Music", approval::Scope::Act), app("com.apple.Books", approval::Scope::View)], ..Settings::default() };
        // "Always" answers granted each app for the task too.
        for bundle in ["com.apple.Notes", "com.apple.Maps", "com.apple.Music", "com.apple.Books"] {
            approval::grant_for_test("revoke-test", bundle);
        }
        // Notes removed, Maps narrowed to view, Music kept, Books widened to act.
        let after = Settings { allowed_apps: vec![app("com.apple.Maps", approval::Scope::View), app("com.apple.Music", approval::Scope::Act), app("com.apple.Books", approval::Scope::Act)], ..Settings::default() };
        assert_eq!(narrowed(&before, &after), ["com.apple.Notes", "com.apple.Maps"]);
        revoke_narrowed(&before, &after);
        assert!(!approval::granted_for_test("revoke-test", "com.apple.Notes"), "removed: the session grant goes");
        assert!(!approval::granted_for_test("revoke-test", "com.apple.Maps"), "narrowed: the session grant goes");
        assert!(approval::granted_for_test("revoke-test", "com.apple.Music"), "kept");
        assert!(approval::granted_for_test("revoke-test", "com.apple.Books"), "widened");
        approval::clear_sessions();
    }

    #[tokio::test]
    async fn a_failed_save_changes_neither_settings_nor_grants() {
        let _serial = PENDING_TESTS.lock().await;
        let notes = AllowedApp { bundle_id: "com.apple.Notes".into(), name: "Notes".into(), scope: approval::Scope::Act };
        let before = Settings { enabled: true, allowed_apps: vec![notes], ..Settings::default() };
        let remove = || SettingsPatch { allowed_apps: Some(Vec::new()), ..Default::default() };
        approval::grant_for_test("save-test", "com.apple.Notes");
        // A folder that does not exist: the write fails.
        let broken = Runtime { root: std::env::temp_dir().join(format!("pandacode-missing-{}", uuid::Uuid::new_v4().simple())), settings: Mutex::new(before.clone()), error: Mutex::new(None) };
        assert!(set_settings_in(Some(&broken), remove(), || panic!("not a turn-off")).unwrap_err().contains("Could not save"));
        assert_eq!(*broken.settings.lock().unwrap(), before, "settings unchanged");
        assert!(approval::granted_for_test("save-test", "com.apple.Notes"), "the grant stays when nothing was saved");
        let dir = std::env::temp_dir().join(format!("pandacode-settings-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let working = Runtime { root: dir.clone(), settings: Mutex::new(before), error: Mutex::new(None) };
        assert!(!set_settings_in(Some(&working), remove(), || panic!("not a turn-off")).unwrap(), "not a turn-off");
        assert!(!approval::granted_for_test("save-test", "com.apple.Notes"), "saved: the grant goes");
        assert!(working.settings.lock().unwrap().allowed_apps.is_empty());
        let _ = std::fs::remove_dir_all(dir);
        approval::clear_sessions();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn settings_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let _serial = PENDING_TESTS.lock().await;
        let dir = std::env::temp_dir().join(format!("pandacode-mode-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = Runtime { root: dir.clone(), settings: Mutex::new(Settings::default()), error: Mutex::new(None) };
        assert!(update_in(Some(&runtime), |current| Ok(Some(Settings { enabled: !current.enabled, ..current.clone() }))).unwrap().is_some());
        let mode = std::fs::metadata(dir.join(SETTINGS_FILE)).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(mode, 0o600);
    }

    #[tokio::test]
    async fn removing_one_app_keeps_an_always_answer_saved_meanwhile() {
        let _serial = PENDING_TESTS.lock().await;
        let dir = std::env::temp_dir().join(format!("pandacode-remove-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let textedit = AllowedApp { bundle_id: "com.apple.TextEdit".into(), name: "TextEdit".into(), scope: approval::Scope::Act };
        let runtime = Runtime { root: dir.clone(), settings: Mutex::new(Settings { allowed_apps: vec![textedit], ..Settings::default() }), error: Mutex::new(None) };
        for bundle in ["com.apple.TextEdit", "com.apple.Notes"] {
            approval::grant_for_test("remove-test", bundle);
        }
        // The window still shows only TextEdit when the user removes it; Notes was just allowed.
        update_in(Some(&runtime), |current| always_allowed(current, "com.apple.Notes", "Notes", approval::Scope::Act)).unwrap();
        let remove: SettingsPatch = serde_json::from_str(r#"{"removeApp":"com.apple.TextEdit"}"#).unwrap();
        set_settings_in(Some(&runtime), remove, || panic!("not a turn-off")).unwrap();
        let apps: Vec<String> = runtime.settings.lock().unwrap().allowed_apps.iter().map(|a| a.bundle_id.clone()).collect();
        assert_eq!(apps, ["com.apple.Notes"], "Notes stays");
        assert!(!approval::granted_for_test("remove-test", "com.apple.TextEdit"), "the removed app's grant goes");
        assert!(approval::granted_for_test("remove-test", "com.apple.Notes"), "only that app is revoked");
        assert!(apply(&Settings::default(), SettingsPatch { remove_app: Some("bad id;rm".into()), ..Default::default() }).is_err(), "bundle id checked");
        let _ = std::fs::remove_dir_all(dir);
        approval::clear_sessions();
    }

    #[tokio::test]
    async fn turning_off_runs_under_the_writes_lock() {
        let _serial = PENDING_TESTS.lock().await;
        let dir = std::env::temp_dir().join(format!("pandacode-off-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = Runtime { root: dir.clone(), settings: Mutex::new(Settings { enabled: true, ..Settings::default() }), error: Mutex::new(None) };
        let ran = std::cell::Cell::new(false);
        let off = || {
            assert!(WRITES.try_lock().is_err(), "a turn-on cannot slip in before the stop");
            ran.set(true);
        };
        assert!(set_settings_in(Some(&runtime), SettingsPatch { enabled: Some(false), ..Default::default() }, off).unwrap());
        assert!(ran.get());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn turning_on_clears_the_stop_latch_and_off_sets_it() {
        let _serial = PENDING_TESTS.lock().await;
        let dir = std::env::temp_dir().join(format!("pandacode-latch-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let runtime = Runtime { root: dir.clone(), settings: Mutex::new(Settings { enabled: true, ..Settings::default() }), error: Mutex::new(None) };
        let (emit, _) = recorder();
        STOPPED_SINCE.store(false, Ordering::SeqCst);
        assert!(set_settings_in(Some(&runtime), SettingsPatch { enabled: Some(false), ..Default::default() }, || turned_off(&emit)).unwrap());
        assert!(stopped_since_enabled(), "turning off is a stop: the latch is set");
        assert!(!set_settings_in(Some(&runtime), SettingsPatch { enabled: Some(true), ..Default::default() }, || panic!("not a turn-off")).unwrap());
        assert!(!stopped_since_enabled(), "turning on clears it");
        stop_all();
        assert!(stopped_since_enabled(), "a stop sets it again");
        STOPPED_SINCE.store(false, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stop_generation_moves() {
        let _serial = PENDING_TESTS.blocking_lock();
        let before = stop_generation();
        stop_all();
        assert!(stop_generation() > before);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pandacode-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unknown_scope_entry_is_skipped_others_kept() {
        let dir = scratch("lenient");
        let file = r#"{"enabled":true,"isolateAgents":true,"future":1,"allowedApps":[
            {"bundleId":"com.apple.Notes","name":"Notes","scope":"admin"},
            {"bundleId":"com.apple.Maps","name":"Maps","scope":"view","extra":true},
            {"bundleId":"com.apple.Music","name":"Music"}]}"#;
        std::fs::write(dir.join(SETTINGS_FILE), file).unwrap();
        let runtime = load(&dir);
        let settings = runtime.settings.lock().unwrap().clone();
        assert!(runtime.error.lock().unwrap().is_none());
        assert!(settings.enabled && settings.isolate_agents);
        let ids: Vec<_> = settings.allowed_apps.iter().map(|a| (a.bundle_id.as_str(), a.scope)).collect();
        assert_eq!(ids, [("com.apple.Maps", approval::Scope::View), ("com.apple.Music", approval::Scope::Act)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_settings_keep_defaults() {
        let dir = scratch("missing");
        let runtime = load(&dir);
        assert_eq!(*runtime.settings.lock().unwrap(), Settings::default());
        assert!(runtime.error.lock().unwrap().is_none());
        assert!(!crate::disclaim::active(), "isolation stays off without a file");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn corrupt_settings_fail_closed_and_are_not_overwritten() {
        let _serial = PENDING_TESTS.lock().await;
        for corrupt in [&b"{\"enabled\": tru"[..], b"{\"isolateAgents\": \"no\"}", b"[]"] {
            let dir = scratch("corrupt");
            let path = dir.join(SETTINGS_FILE);
            std::fs::write(&path, corrupt).unwrap();
            let runtime = load(&dir);
            let settings = runtime.settings.lock().unwrap().clone();
            assert!(!settings.enabled && settings.isolate_agents, "off and isolated");
            assert_eq!(crate::disclaim::active(), cfg!(target_os = "macos"), "isolation applies");
            assert!(runtime.error.lock().unwrap().as_deref().unwrap().contains(SETTINGS_FILE));
            let patch = SettingsPatch { enabled: Some(true), isolate_agents: Some(false), ..Default::default() };
            let refused = set_settings_in(Some(&runtime), patch, || panic!("not a turn-off")).unwrap_err();
            assert!(refused.contains(SETTINGS_FILE), "{refused}");
            assert_eq!(std::fs::read(&path).unwrap(), corrupt, "the file is not overwritten");
            assert!(!runtime.settings.lock().unwrap().enabled);
            // Fixed by the user: the next save reads it and goes through.
            std::fs::write(&path, br#"{"allowedApps":[{"bundleId":"com.apple.Notes","name":"Notes"}]}"#).unwrap();
            let patch = SettingsPatch { allow_terminals: Some(true), ..Default::default() };
            set_settings_in(Some(&runtime), patch, || panic!("not a turn-off")).unwrap();
            assert!(runtime.error.lock().unwrap().is_none());
            let saved = runtime.settings.lock().unwrap().clone();
            assert!(saved.allow_terminals && !saved.isolate_agents && saved.allowed_apps.len() == 1);
            assert!(!crate::disclaim::active());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_settings_fail_closed() {
        let dir = scratch("unreadable");
        // A directory where the file should be: it exists but cannot be read.
        std::fs::create_dir_all(dir.join(SETTINGS_FILE)).unwrap();
        let runtime = load(&dir);
        assert!(runtime.settings.lock().unwrap().isolate_agents);
        assert!(runtime.error.lock().unwrap().as_deref().unwrap().contains("could not be read"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
