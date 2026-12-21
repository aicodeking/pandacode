//! Menu bar item: a popover (`?view=tray`) with running tasks, finished tasks not yet
//! viewed, and plan usage. Usage is checked only when the popover opens or on Refresh.

use crate::{
    agent_usage::Usage,
    storage::{ListedProject, Session},
    AppState,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{
    image::Image,
    menu::{Menu, MenuEvent, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Rect, WebviewWindow,
};

const ID: &str = "pandacode";
const LABEL: &str = "tray";
const STOP_COMPUTER: &str = "stop-computer-use";
const WIDTH: f64 = 340.0;
const MAX_HEIGHT: f64 = 560.0;
const GAP: f64 = 6.0;
const SECTION_LIMIT: usize = 10;
const FULLSCREEN_EXIT: Duration = Duration::from_millis(1000);
/// Finished since last viewed, with whether the turn failed; in memory, so a restart starts clean.
static UNSEEN: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
static USAGE: Mutex<BTreeMap<String, Usage>> = Mutex::new(BTreeMap::new());
static CHECKING: AtomicUsize = AtomicUsize::new(0);
/// The icon the popover hangs from and its current logical height.
static ANCHOR: Mutex<Option<(Rect, f64)>> = Mutex::new(None);
/// Clicking the icon blurs the open popover first; that click must not reopen it.
static BLURRED: Mutex<Option<Instant>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The icon's right-click menu, in the persisted UI language so it is never English for a zh user.
/// "Stop computer actions" is listed only while computer use is on (the menu bar counterpart of
/// the stop hotkey: it stops what agents are doing now, and computer use stays on).
fn menu(app: &AppHandle, computer_use: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let (open, quit_label) = crate::ui_language::tray_labels();
    let show = MenuItem::with_id(app, "show", open, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
    if computer_use {
        let stop = MenuItem::with_id(app, STOP_COMPUTER, "Stop computer actions", true, None::<&str>)?;
        return Menu::with_items(app, &[&stop, &show, &quit]);
    }
    Menu::with_items(app, &[&show, &quit])
}

/// Shows or hides "Stop computer actions" after the setting changes.
pub(crate) fn sync_computer(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(ID) else { return };
    if let Err(error) = menu(app, crate::computer::settings().enabled).and_then(|menu| tray.set_menu(Some(menu))) {
        eprintln!("Menu bar item menu: {error}");
    }
}

/// Registers the tray icon before the main window's close handler is installed.
pub(crate) fn setup(app: &AppHandle) -> tauri::Result<()> {
    let menu = menu(app, crate::computer::settings().enabled)?;
    TrayIconBuilder::with_id(ID)
        .icon(Image::from_bytes(include_bytes!("../icons/tray-template@2x.png"))?)
        .icon_as_template(true)
        .tooltip("PandaCode")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } = event {
                if let Err(error) = toggle(tray.app_handle(), rect) {
                    eprintln!("Menu bar popover failed: {error}");
                }
            }
        })
        .build(app)?;
    Ok(())
}

/// The frontend picked another language: rebuild the menu and retitle the launcher.
pub(crate) fn apply_language(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id(ID) {
        match menu(app, crate::computer::settings().enabled) {
            Ok(menu) => {
                let _ = tray.set_menu(Some(menu));
            }
            Err(error) => eprintln!("Menu bar menu rebuild failed: {error}"),
        }
    }
    if let Some(window) = app.get_webview_window("launcher") {
        let _ = window.set_title(crate::ui_language::launcher_title());
    }
}

/// Updates the icon title off the caller's thread, so callers may hold any lock.
pub(crate) fn refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || rebuild(&app));
}

pub(crate) fn finished(app: &AppHandle, session_id: &str, stopped: bool, successful: bool) {
    if !stopped {
        lock(&UNSEEN).insert(session_id.into(), !successful);
    }
    refresh(app);
}

#[tauri::command]
pub(crate) fn tray_seen(app: AppHandle, session_id: String) {
    if lock(&UNSEEN).remove(&session_id).is_some() {
        refresh(&app);
    }
}

fn rebuild(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(ID) else { return };
    match crate::listed_sessions(&app.state::<AppState>()) {
        Ok(sessions) => {
            let running = sessions.iter().filter(|s| !s.archived && s.status == "running").count();
            let _ = tray.set_title((running > 0).then(|| running.to_string()));
        }
        Err(error) => eprintln!("Menu bar item could not list tasks: {error}"),
    }
    let _ = app.emit_to(LABEL, "tray-changed", ());
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id.as_ref() {
        "show" => show(app),
        "quit" => app.exit(0),
        STOP_COMPUTER => {
            crate::computer::user_stop(app);
        }
        _ => {}
    }
}

pub fn show(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main").or_else(|| reopen_main_window(app)) else { return };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

/// The configured window the menu bar item opens: the workspace window, labelled `main`.
fn workspace_window(config: &tauri::utils::config::Config) -> Option<&tauri::utils::config::WindowConfig> {
    config.app.windows.iter().find(|window| window.label == "main")
}

/// The workspace window when the close button left nothing behind: build it again from the app
/// config, so "Open PandaCode" opens a window instead of doing nothing. `hide_on_close` normally
/// keeps the window alive; this is the fallback for when it did not, where a new window is the
/// only way back to the tasks.
fn reopen_main_window(app: &AppHandle) -> Option<WebviewWindow> {
    let config = workspace_window(app.config())?.clone();
    match tauri::WebviewWindowBuilder::from_config(app, &config).and_then(|builder| builder.build()) {
        Ok(window) => {
            crate::install_main_window(app, &window);
            Some(window)
        }
        Err(error) => {
            eprintln!("Workspace window could not be reopened: {error}");
            None
        }
    }
}

/// True when closing the main window quits the app rather than hiding it (see `hide_on_close`).
pub(crate) fn main_close_quits(app: &AppHandle) -> bool {
    close_quits(cfg!(target_os = "linux"), app.tray_by_id(ID).is_some())
}

fn close_quits(linux: bool, has_tray: bool) -> bool {
    linux || !has_tray
}

/// Closing the main window hides it, so `show` and every other path that brings it back still
/// find it and its page keeps working. Without a menu bar item nothing could reopen it: quit.
/// Linux always quits: a tray icon can exist yet be invisible (GNOME without an appindicator
/// extension, many Wayland compositors), which would leave agents running with no way back.
pub(crate) fn hide_on_close(window: &WebviewWindow) {
    let main = window.clone();
    window.on_window_event(move |event| {
        let tauri::WindowEvent::CloseRequested { api, .. } = event else { return };
        api.prevent_close();
        close_main(main.app_handle());
    });
}

/// What both the red close button and the app menu's Hide PandaCode (Cmd+W) do to the main
/// window: one decision tree, so the menu shortcut cannot take a path the close button would
/// not on a newer macOS (#663). With no main window there is nothing to hide; the menu bar's
/// Open PandaCode rebuilds one.
pub(crate) fn close_main(app: &AppHandle) {
    if main_close_quits(app) {
        app.exit(0);
    } else if let Some(window) = app.get_webview_window("main") {
        if cfg!(target_os = "macos") && window.is_fullscreen().unwrap_or(false) {
            // Hiding a window in native fullscreen leaves its black Space behind.
            // ponytail: a fixed wait for the exit animation; a reopen inside it is hidden again.
            let _ = window.set_fullscreen(false);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(FULLSCREEN_EXIT).await;
                let _ = window.hide();
            });
        } else {
            let _ = window.hide();
        }
    }
}

fn hide(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.hide();
    }
}

fn toggle(app: &AppHandle, rect: Rect) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(LABEL) {
        let just_blurred = lock(&BLURRED).is_some_and(|at| at.elapsed() < Duration::from_millis(300));
        if window.is_visible().unwrap_or(false) || just_blurred {
            return window.hide();
        }
        open(app, &window, rect)
    } else {
        let window = tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::App("index.html?view=tray".into()))
            .title("PandaCode")
            .inner_size(WIDTH, 420.0)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .shadow(true)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true)
            .visible(false)
            .on_navigation(|url| {
                let local = (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                    || (url.scheme() == "http" && url.host_str() == Some("tauri.localhost"))
                    || (cfg!(debug_assertions)
                        && url.scheme() == "http"
                        && url.host_str() == Some("127.0.0.1")
                        && url.port() == Some(1420));
                local && matches!(url.path(), "/index.html" | "/")
            })
            .build()?;
        if let Err(error) = crate::appearance::setup(&window) {
            eprintln!("Menu bar popover appearance: {error}");
        }
        let handle = app.clone();
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Focused(false)) {
                *lock(&BLURRED) = Some(Instant::now());
                hide(&handle);
            }
        });
        open(app, &window, rect)
    }
}

fn open(app: &AppHandle, window: &WebviewWindow, rect: Rect) -> tauri::Result<()> {
    let height = lock(&ANCHOR).map_or(420.0, |(_, height)| height);
    *lock(&ANCHOR) = Some((rect, height));
    place(window, rect, height);
    window.show()?;
    window.set_focus()?;
    let _ = app.emit_to(LABEL, "tray-changed", ());
    refresh_usage(app, false);
    Ok(())
}

/// Centered under the icon (above it when the icon sits at the bottom), inside the work area.
fn place(window: &WebviewWindow, rect: Rect, height: f64) {
    let icon = rect.position.to_physical::<f64>(1.0);
    let size = rect.size.to_physical::<f64>(1.0);
    let Some(monitor) = window.monitor_from_point(icon.x + size.width / 2.0, icon.y).ok().flatten() else { return };
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let (width, height) = (WIDTH * scale, height * scale);
    let _ = window.set_size(PhysicalSize::new(width.round() as u32, height.round() as u32));
    let (x, y) = position(
        (icon.x, icon.y, size.width, size.height),
        (width, height),
        (area.position.x as f64, area.position.y as f64, area.size.width as f64, area.size.height as f64),
        GAP * scale,
    );
    let _ = window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

fn position(icon: (f64, f64, f64, f64), window: (f64, f64), area: (f64, f64, f64, f64), gap: f64) -> (f64, f64) {
    let (ix, iy, iw, ih) = icon;
    let (w, h) = window;
    let (ax, ay, aw, ah) = area;
    let x = (ix + iw / 2.0 - w / 2.0).clamp(ax + gap, (ax + aw - w - gap).max(ax + gap));
    let below = (iy + ih + gap).max(ay + gap);
    let y = if below + h > ay + ah && iy - gap - h >= ay { iy - gap - h } else { below };
    (x, y)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrayTask {
    id: String,
    title: String,
    project: String,
    provider: String,
    /// Run start for running and waiting tasks, last activity for finished ones (ms).
    at: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    failed: bool,
}

#[derive(Serialize)]
pub(crate) struct TraySnapshot {
    running: Vec<TrayTask>,
    waiting: Vec<TrayTask>,
    finished: Vec<TrayTask>,
    usage: Vec<Usage>,
    checking: bool,
    /// PandaCode is running Claude Code for the global Claude setup's check:
    /// its row says "Asking Claude Code…".
    #[serde(rename = "askingClaude")]
    asking_claude: bool,
}

/// Async with the reads on the blocking pool: a sync command would lock the store on the main
/// thread. Locks in turn, never nested: agents then store (`listed_sessions`), store
/// (projects), `UNSEEN`, `USAGE`; each guard is dropped before the next and before `snapshot`.
#[tauri::command]
pub(crate) async fn tray_snapshot(app: AppHandle) -> Result<TraySnapshot, String> {
    crate::blocking(move || {
        let state = app.state::<AppState>();
        let sessions = crate::listed_sessions(&state)?;
        let projects = state
            .store
            .lock()
            .map_err(|e| e.to_string())?
            .listed_projects()?;
        let unseen = lock(&UNSEEN).clone();
        let usage: Vec<Usage> = lock(&USAGE).values().cloned().collect();
        Ok(snapshot(&sessions, &projects, &unseen, usage))
    })
    .await
}

fn snapshot(sessions: &[Session], projects: &[ListedProject], unseen: &BTreeMap<String, bool>, usage: Vec<Usage>) -> TraySnapshot {
    let projects: HashMap<&str, &str> = projects.iter()
        .map(|listed| {
            let project = &listed.project;
            let name = project.display_name.as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(project.name.as_str());
            (project.id.as_str(), name)
        })
        .collect();
    let task = |s: &Session, at: i64| TrayTask {
        id: s.id.clone(),
        title: s.title.clone(),
        project: projects.get(s.project_id.as_str()).copied().unwrap_or_default().to_owned(),
        provider: s.provider.clone(),
        at,
        failed: unseen.get(&s.id).copied().unwrap_or(false),
    };
    let live = || sessions.iter().filter(|s| !s.archived);
    let started = |s: &Session| task(s, s.last_prompt_at.unwrap_or(s.updated_at));
    let section = |status: &str| live().filter(|s| s.status == status).take(SECTION_LIMIT).map(started).collect();
    TraySnapshot {
        running: section("running"),
        waiting: section("waiting"),
        finished: live()
            .filter(|s| unseen.contains_key(&s.id) && !matches!(s.status.as_str(), "running" | "waiting"))
            .take(SECTION_LIMIT)
            .map(|s| task(s, s.last_response_at.unwrap_or(s.updated_at)))
            .collect(),
        usage,
        checking: CHECKING.load(Ordering::SeqCst) > 0,
        asking_claude: crate::agent_usage_claude::asking_for(""),
    }
}

#[tauri::command]
pub(crate) fn tray_open(app: AppHandle, session_id: String) {
    lock(&UNSEEN).remove(&session_id);
    hide(&app);
    show(&app);
    let _ = app.emit_to("main", "tray-open-session", session_id);
    refresh(&app);
}

#[tauri::command]
pub(crate) fn tray_refresh_usage(app: AppHandle) {
    refresh_usage(&app, true);
}

#[tauri::command]
pub(crate) fn tray_show_app(app: AppHandle) {
    hide(&app);
    show(&app);
}

#[tauri::command]
pub(crate) fn tray_hide(app: AppHandle) {
    hide(&app);
}

#[tauri::command]
pub(crate) fn tray_quit(app: AppHandle) {
    app.exit(0);
}

/// Fits the window to its content; the page scrolls inside past `MAX_HEIGHT`.
#[tauri::command]
pub(crate) fn tray_resize(app: AppHandle, height: f64) {
    let height = if height.is_finite() { height.clamp(60.0, MAX_HEIGHT) } else { return };
    let mut anchor = lock(&ANCHOR);
    let Some((rect, _)) = *anchor else { return };
    *anchor = Some((rect, height));
    drop(anchor);
    if let Some(window) = app.get_webview_window(LABEL) {
        place(&window, rect, height);
    }
}

/// Whether a result gets a row in the popover: any with windows; for Claude
/// also one without (a rate limit, an expired login…), so its row shows the
/// state instead of silently disappearing, but a "no login" result only when
/// Claude Code is installed (a Codex-only setup gets no permanent "Sign-in
/// needed" row). Other agents without limits (not set up) stay out.
fn shown_in_popover(provider: &str, usage: &crate::agent_usage::Usage, claude_installed: bool) -> bool {
    if !usage.windows.is_empty() {
        return true;
    }
    // A setup that isn't the subscription (an API key, say) has no limits
    // here: the panel explains it, the menu bar leaves it out.
    let not_subscription = usage.action == Some("apiConnection");
    provider == "claude" && usage.status != "unsupported" && !not_subscription && (claude_installed || usage.status != "signedOut")
}

/// While a Claude check runs, the popover is told twice a second, so its
/// Claude row can say "Asking Claude Code…" once PandaCode runs it; a row
/// with nothing yet shows the saved reading meanwhile (`show_saved`).
fn asking_ticker(app: AppHandle) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        let mut was = false;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let asking = crate::agent_usage_claude::asking_for("");
            if show_saved(crate::agent_usage_claude::saved_for("").await) || asking != was {
                was = asking;
                let _ = app.emit_to(LABEL, "tray-changed", ());
            }
        }
    })
}

/// Puts the saved Claude reading (stale) in the popover while its check runs,
/// unless the row already shows something; whether it did.
fn show_saved(saved: Option<Usage>) -> bool {
    let Some(saved) = saved.filter(|saved| !saved.windows.is_empty()) else { return false };
    let mut all = lock(&USAGE);
    if all.contains_key("claude") {
        return false;
    }
    all.insert("claude".into(), saved);
    true
}

/// Claude and Codex, plus every agent a task has used.
fn usage_providers(app: &AppHandle) -> BTreeSet<String> {
    let mut providers: BTreeSet<String> = ["claude", "codex"].map(String::from).into();
    if let Ok(store) = app.state::<AppState>().store.lock() {
        if let Ok(mut statement) = store.db.prepare("SELECT DISTINCT provider FROM sessions") {
            if let Ok(rows) = statement.query_map([], |row| row.get::<_, String>(0)) {
                providers.extend(rows.flatten());
            }
        }
    }
    providers
}

/// Checks every provider of `usage_providers`; each result updates the popover. Returns at
/// once: callers run on the main thread (the tray click, `tray_refresh_usage`), so the store
/// is read on the blocking pool.
fn refresh_usage(app: &AppHandle, refresh_now: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let reader = app.clone();
        let providers = match tauri::async_runtime::spawn_blocking(move || usage_providers(&reader)).await {
            Ok(providers) => providers,
            Err(error) => {
                eprintln!("Menu bar item could not list the agents to check: {error}");
                return;
            }
        };
        check_usage(&app, providers, refresh_now);
    });
}

fn check_usage(app: &AppHandle, providers: BTreeSet<String>, refresh_now: bool) {
    CHECKING.fetch_add(providers.len(), Ordering::SeqCst);
    let _ = app.emit_to(LABEL, "tray-changed", ());
    for provider in providers {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let ticker = (provider == "claude").then(|| asking_ticker(app.clone()));
            let queried = crate::agent_usage::query_usage(provider.clone(), refresh_now).await;
            if let Some(ticker) = ticker {
                ticker.abort();
            }
            if let Ok(usage) = queried {
                // Looked up off the async threads, before taking the lock (it touches the disk).
                let installed = provider == "claude"
                    && tokio::task::spawn_blocking(|| crate::providers::executable("claude").is_some()).await.unwrap_or(false);
                let mut all = lock(&USAGE);
                if shown_in_popover(&provider, &usage, installed) {
                    all.insert(provider, usage);
                } else {
                    all.remove(&provider);
                }
            }
            CHECKING.fetch_sub(1, Ordering::SeqCst);
            let _ = app.emit_to(LABEL, "tray-changed", ());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_snapshot_uses_the_project_display_name_or_folder_name() {
        let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut session = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        session.status = "running".into();
        let mut projects = store.listed_projects().unwrap();
        for (display_name, expected) in [
            (None, project.name.as_str()),
            (Some(" \t "), project.name.as_str()),
            (Some("  Workbench HQ  "), "Workbench HQ"),
        ] {
            projects[0].project.display_name = display_name.map(str::to_owned);
            let result = snapshot(std::slice::from_ref(&session), &projects, &BTreeMap::new(), vec![]);
            assert_eq!(result.running[0].project, expected);
        }
    }

    #[test]
    fn a_claude_result_without_windows_keeps_its_row_with_its_state() {
        use crate::agent_usage::Usage;
        let mut limited = Usage::empty("claude", "error", "Claude's usage service is rate limited.");
        limited.action = Some("rateLimited");
        assert!(shown_in_popover("claude", &limited, false), "a login exists: its state shows");
        let no_login = Usage::empty("claude", "signedOut", "Sign in.");
        assert!(shown_in_popover("claude", &no_login, true), "Claude Code installed: sign-in needed shows");
        assert!(!shown_in_popover("claude", &no_login, false), "not installed and no login: no row");
        assert!(!shown_in_popover("kimi", &Usage::empty("kimi", "unavailable", "Not set up."), true), "others without limits stay out");
        assert!(!shown_in_popover("claude", &Usage::empty("claude", "unsupported", ""), true));
        let api_key = Usage { action: Some("apiConnection"), ..Usage::empty("claude", "unavailable", "Claude is launched with ANTHROPIC_API_KEY set.") };
        assert!(!shown_in_popover("claude", &api_key, true), "not your subscription: panel only");
    }

    #[test]
    fn while_claude_is_checked_the_saved_reading_fills_an_empty_row_only() {
        lock(&USAGE).remove("claude");
        let mut saved = Usage::empty("claude", "ready", "");
        saved.stale = true;
        assert!(!show_saved(Some(saved.clone())), "no windows: nothing to show");
        saved.windows.push(crate::agent_usage::UsageWindow::new("Weekly", 21.0, None));
        assert!(!show_saved(None));
        assert!(show_saved(Some(saved.clone())), "an empty row shows it");
        assert!(lock(&USAGE)["claude"].stale);
        let fresh = Usage::empty("claude", "ready", "");
        lock(&USAGE).insert("claude".into(), fresh);
        assert!(!show_saved(Some(saved)), "a row with a result keeps it");
        assert!(!lock(&USAGE)["claude"].stale);
        lock(&USAGE).remove("claude");
    }

    #[test]
    fn tray_position_centers_under_icon_and_clamps() {
        let area = (0.0, 25.0, 1440.0, 875.0);
        assert_eq!(position((700.0, 0.0, 40.0, 24.0), (340.0, 400.0), area, 6.0), (550.0, 31.0));
        assert_eq!(position((1420.0, 0.0, 20.0, 24.0), (340.0, 400.0), area, 6.0), (1094.0, 31.0));
        assert_eq!(position((0.0, 0.0, 20.0, 24.0), (340.0, 400.0), area, 6.0).0, 6.0);
        // A bottom taskbar icon opens the popover above it.
        assert_eq!(position((700.0, 870.0, 40.0, 30.0), (340.0, 400.0), (0.0, 0.0, 1440.0, 870.0), 6.0), (550.0, 464.0));
    }

    #[test]
    fn closing_the_main_window_quits_on_linux_or_without_a_menu_bar_item() {
        assert!(close_quits(true, true), "Linux quits even with a tray icon");
        assert!(close_quits(true, false));
        assert!(close_quits(false, false), "nothing could reopen the window");
        assert!(!close_quits(false, true), "macOS and Windows with a menu bar item only hide");
    }

    #[test]
    fn desktop_startup_builds_the_tray_after_the_first_frame_then_defers_its_refresh() {
        // Native tray creation requires the GUI event loop on the main thread, and it waits for the
        // window's first usable frame (`boot_painted`), with a fallback for a window that never reports.
        let lib = include_str!("lib.rs");
        let start = lib.split_once("fn start_tray(").expect("one place builds the menu bar item").1;
        let start = start.split_once("\n}\n").unwrap().0;
        assert!(start.contains("run_on_main_thread"));
        let setup = start.find("tray::setup(&handle)").expect("start_tray builds the tray");
        let refresh = start.find("defer_startup(&handle, \"menu-bar-item\", |app| tray::refresh(&app))").expect("the first task-list refresh is deferred");
        assert!(setup < refresh);
        let painted = include_str!("early_startup.rs").split_once("fn boot_painted(").unwrap().1.split_once("\n}\n").unwrap().0;
        assert!(painted.contains("start_tray(&app)"), "the first frame builds the tray");
        let startup = lib.split_once(".setup(|app| {").unwrap().1;
        assert!(startup.contains("start_tray(&fallback)"), "a window that never reports still gets the tray");
        assert!(!startup.contains("tray::setup(app.handle())"), "setup no longer builds the tray before the first frame");

        let tray_setup = include_str!("tray.rs").split_once("pub(crate) fn setup(").unwrap().1;
        let tray_setup = tray_setup.split_once("pub(crate) fn refresh(").unwrap().0;
        assert!(tray_setup.contains(".build(app)?"));
        assert!(!tray_setup.contains("refresh(app)"));
    }

    #[test]
    fn open_rebuilds_the_window_it_looks_for() {
        let mut config = tauri::utils::config::Config::default();
        config.app.windows = vec![tauri::utils::config::WindowConfig { label: "main".into(), ..Default::default() }];
        assert!(workspace_window(&config).is_some(), "the workspace window is the one show finds");
        config.app.windows[0].label = "renamed".into();
        assert!(workspace_window(&config).is_none(), "only the window show looks for is rebuilt");
    }
}
