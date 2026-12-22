//! A failed renderer can leave a blank window while the native app is healthy.
//! macOS uses Tauri's termination callback. WebKitGTK and WebView2 use the
//! platform view on its UI thread. Never log URLs, page text or browser labels.
//! Each webview has its own reload budget, so a hostile page killing its own renderer (browser content) or memory
//! pressure ending every renderer at once never spends `main`'s. When `main` runs out, a
//! native dialog offers a restart instead of leaving a blank window.

use std::collections::HashMap;

/// Terminations within this window count towards a webview's limit.
pub const WEB_CRASH_WINDOW_MS: u64 = 60 * 1000;
/// Reloads allowed per webview within the window; the next termination is not reloaded.
pub const MAX_WEB_RELOADS: usize = 3;
/// PandaCode's own webviews (tauri.conf.json, tray.rs, overlay.rs, agents_dock.rs). Any other
/// label (the in-app browser is `browser-guest`, browser.rs) is browser content: reloaded
/// within its budget, but never reported.
const APP_WEBVIEWS: [&str; 4] = ["main", "tray", "launcher", "agents-dock"];
const MAIN: &str = "main";

pub fn is_app_webview(label: &str) -> bool {
    APP_WEBVIEWS.contains(&label)
}

/// A termination at `at` still counts at `now` (one dated after `now`, a clock set back, does not).
fn in_window(at: u64, now: u64) -> bool {
    at <= now && now - at < WEB_CRASH_WINDOW_MS
}

/// Termination times kept, with whether to reload after the newest (`now`).
pub fn should_reload(history: &[u64], now: u64) -> (Vec<u64>, bool) {
    let mut recent: Vec<u64> = history.iter().copied().filter(|at| in_window(*at, now)).collect();
    let reload = recent.len() < MAX_WEB_RELOADS;
    recent.push(now);
    // Only the three newest timestamps can affect the next decision.
    recent.drain(..recent.len().saturating_sub(MAX_WEB_RELOADS));
    (recent, reload)
}

/// One termination of webview `label` at `now`, against per-label budgets. Labels with no
/// termination left in the window are dropped, so closed webviews (browser tabs) do not pile up.
pub fn record(budgets: &mut HashMap<String, Vec<u64>>, label: &str, now: u64) -> bool {
    budgets.retain(|_, history| history.iter().any(|at| in_window(*at, now)));
    let history = budgets.entry(label.to_owned()).or_default();
    let (next, reload) = should_reload(history, now);
    *history = next;
    reload
}

type ReloadBudget = std::sync::LazyLock<std::sync::Mutex<HashMap<String, Vec<u64>>>>;
static BUDGETS: ReloadBudget = std::sync::LazyLock::new(Default::default);

#[cfg(target_os = "macos")]
pub fn on_terminate(webview: &tauri::Webview) {
    recover(webview, "web content process ended", true, || webview.reload().is_ok());
}

// Hand the restart action to the prompt only. A failed reload must never
// restart the host (and terminate running agents) without user consent.
fn reload_outcome<R: FnOnce()>(
    label: &str,
    allowed: bool,
    reloadable: bool,
    reload: impl FnOnce() -> bool,
    prompt: impl FnOnce(R),
    restart: R,
) -> &'static str {
    let action = if !allowed {
        "reload limit reached"
    } else if !reloadable {
        "restart required"
    } else if reload() {
        return "reload requested";
    } else {
        "reload failed"
    };
    if label == MAIN {
        prompt(restart);
    }
    action
}

fn recover(webview: &tauri::Webview, reason: &'static str, reloadable: bool, reload: impl FnOnce() -> bool) {
    let now = super::guard::now_ms();
    let label = webview.label();
    let allowed = {
        let mut budgets = BUDGETS.lock().unwrap_or_else(|p| p.into_inner());
        record(&mut budgets, label, now)
    };
    let app = tauri::Manager::app_handle(webview);
    let handle = app.clone();
    let action = reload_outcome(label, allowed, reloadable, reload,
        |restart| offer_restart(app, restart), move || handle.request_restart());
    if is_app_webview(label) {
        report(label, reason, action, now);
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn install(app: &tauri::AppHandle) {
    use tauri::Manager;
    // Desktop builds main after setup. Serve can already have a hidden
    // main, whose ready callback ran before the plugin was registered.
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let plugin = tauri::plugin::Builder::<tauri::Wry>::new("renderer-recovery")
            .on_webview_ready(watch)
            .build();
        if let Err(error) = app.plugin(plugin) {
            eprintln!("Could not watch new webviews: {error}");
        }
        for view in app.webviews().into_values() {
            watch(view);
        }
    });
}

#[cfg(any(windows, target_os = "linux"))]
fn watch(view: tauri::Webview) {
    let app = tauri::Manager::app_handle(&view).clone();
    let label = view.label().to_owned();
    if let Err(error) = view.with_webview(move |platform| {
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::{WebProcessTerminationReason, WebViewExt};
            platform.inner().connect_web_process_terminated(move |_, reason| {
                match reason {
                    WebProcessTerminationReason::TerminatedByApi => (),
                    WebProcessTerminationReason::ExceededMemoryLimit => failed(&app, &label, "web process exceeded memory limit", true),
                    _ => failed(&app, &label, "web process terminated", true),
                }
            });
        }
        #[cfg(windows)]
        if let Err(error) = watch_webview2(platform, app, label) {
            eprintln!("Could not register WebView2 recovery: {error}");
        }
    }) {
        eprintln!("Could not watch webview: {error}");
    }
}

// WebView2 invalidates the controller on browser exit. Reload cannot recreate it.
#[cfg(any(windows, test))]
const BROWSER_PROCESS_EXITED: (&str, bool) = ("browser process exited", false);

#[cfg(windows)]
fn watch_webview2(platform: tauri::webview::PlatformWebview, app: tauri::AppHandle, label: String) -> windows::core::Result<()> {
    use webview2_com::{ProcessFailedEventHandler, Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED as BROWSER_EXIT,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED as RENDER_EXIT,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE as HUNG,
    }};
    let callback = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
        use tauri::Manager;
        let Some(args) = args else { return Ok(()) };
        let mut kind = RENDER_EXIT;
        // SAFETY: live callback args and a writable out parameter on the UI thread.
        unsafe { args.ProcessFailedKind(&mut kind)?; }
        let (reason, reloadable) = match kind {
            BROWSER_EXIT => BROWSER_PROCESS_EXITED,
            RENDER_EXIT => ("renderer exited", true),
            HUNG => ("renderer unresponsive", true),
            _ => return Ok(()),
        };
        if let Some(view) = app.get_webview(&label) {
            // SAFETY: ProcessFailed supplies the live ICoreWebView2 on its UI
            // thread. Tauri dispatch alone does not propagate Reload's HRESULT.
            recover(&view, reason, reloadable, || {
                sender.is_some_and(|native| unsafe { native.Reload() }.is_ok())
            });
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: with_webview runs on the controller's owning UI thread. The view
    // retains the handler, which looks the view up by label on failure.
    unsafe { platform.controller().CoreWebView2()?.add_ProcessFailed(&callback, &mut token) }
}

#[cfg(target_os = "linux")]
fn failed(app: &tauri::AppHandle, label: &str, reason: &'static str, reloadable: bool) {
    use tauri::Manager;
    if let Some(view) = app.get_webview(label) {
        recover(&view, reason, reloadable, || view.reload().is_ok());
    }
}

fn report(label: &str, reason: &str, action: &str, now: u64) {
    let cause = format!("The {label:?} webview's {reason}. Recovery: {action}.");
    eprintln!("{cause}");
    if let Some(dir) = super::link::data_dir() {
        if let Err(error) = super::report::write(dir, super::report::Kind::Webview, now, &super::report::death_text(&cause, now)) {
            eprintln!("Could not write a webview crash report: {error}");
        }
    }
}

/// What the restart dialog says. "Not Now" leaves the blank window as it is, so the message
/// names the way back: quitting and reopening.
const RESTART_MESSAGE: &str = "PandaCode's window keeps failing. Restarting usually fixes it but stops running agents. Not Now keeps the window blank until you quit and reopen.";

/// The window's content keeps failing: ask, then restart through the normal quit path (a
/// deliberate exit, so the guard does not count it as a crash).
fn offer_restart(app: &tauri::AppHandle, confirmed: impl FnOnce() + Send + 'static) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    // A hung WebView2 renderer can repeat the notification while a dialog is up.
    use std::sync::atomic::{AtomicBool, Ordering};
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::AcqRel) { return; }
    app.dialog()
        .message(RESTART_MESSAGE)
        .title("PandaCode needs to restart")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Restart PandaCode".into(), "Not Now".into()))
        .show(move |restart| {
            ASKING.store(false, Ordering::Release);
            if restart {
                confirmed();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview2_browser_process_exited_only_prompts_main_and_waits_for_consent() {
        let (_, reloadable) = BROWSER_PROCESS_EXITED;
        for (label, expected) in [(MAIN, 1), ("browser-guest", 0)] {
            let (mut attempts, mut prompts, mut restarts) = (0, 0, 0);
            let action = reload_outcome(label, true, reloadable, || {
                attempts += 1;
                true
            }, |_confirm| prompts += 1, || restarts += 1);
            assert_eq!(action, "restart required");
            assert_eq!((attempts, prompts, restarts), (0, expected, 0));
        }
    }

    #[test]
    fn main_native_reload_failure_offers_restart_once() {
        let mut budgets = HashMap::new();
        for (label, expected_prompts) in [(MAIN, 1), ("browser-guest", 0)] {
            let allowed = record(&mut budgets, label, 1);
            let (mut attempts, mut prompts, mut restarts) = (0, 0, 0);
            let action = reload_outcome(label, allowed, true, || {
                let dispatch: Result<(), ()> = Ok(());
                dispatch.and_then(|()| {
                    attempts += 1;
                    Err::<(), _>(()) // native Reload failed on the UI thread
                }).is_ok()
            }, |_confirm| prompts += 1, || restarts += 1);
            assert_eq!(action, "reload failed");
            assert_eq!((attempts, prompts, restarts), (1, expected_prompts, 0));
        }
    }

    #[test]
    fn reloads_stop_after_the_limit_and_resume_after_the_window() {
        let mut history = Vec::new();
        let mut reloads = Vec::new();
        for at in [0, 1_000, 2_000, 3_000] {
            let (next, reload) = should_reload(&history, at);
            history = next;
            reloads.push(reload);
        }
        assert_eq!(reloads, [true, true, true, false]);
        let (_, reload) = should_reload(&history, 3_000 + WEB_CRASH_WINDOW_MS);
        assert!(reload);
    }

    #[test]
    fn repeated_hangs_keep_a_bounded_sliding_budget() {
        let mut budgets = HashMap::new();
        for at in 0..1000 {
            assert_eq!(record(&mut budgets, MAIN, at), at < MAX_WEB_RELOADS as u64);
        }
        assert_eq!(budgets[MAIN], [997, 998, 999]);
        assert!(!record(&mut budgets, MAIN, WEB_CRASH_WINDOW_MS));
        assert!(record(&mut budgets, MAIN, WEB_CRASH_WINDOW_MS + 1000));
    }

    #[test]
    fn each_webview_has_its_own_budget() {
        let mut budgets = HashMap::new();
        // A hostile page kills its renderer over and over…
        let browser: Vec<bool> = (0..5).map(|i| record(&mut budgets, "browser-guest", i)).collect();
        assert_eq!(browser, [true, true, true, false, false]);
        // …and memory pressure then ends every renderer at once: main still reloads.
        assert!(["main", "tray", "launcher", "agents-dock"].iter().all(|label| record(&mut budgets, label, 10)));
    }

    #[test]
    fn webviews_with_no_recent_termination_are_forgotten() {
        let mut budgets = HashMap::new();
        record(&mut budgets, "browser-guest", 0);
        record(&mut budgets, "main", WEB_CRASH_WINDOW_MS - 1);
        assert_eq!(budgets.len(), 2);
        record(&mut budgets, "tray", WEB_CRASH_WINDOW_MS);
        let mut labels: Vec<&str> = budgets.keys().map(String::as_str).collect();
        labels.sort_unstable();
        assert_eq!(labels, ["main", "tray"]);
    }

    #[test]
    fn the_restart_dialog_says_agents_stop_and_how_to_restart_later() {
        assert!(RESTART_MESSAGE.contains("Restarting usually fixes it but stops running agents."));
        assert!(RESTART_MESSAGE.ends_with("Not Now keeps the window blank until you quit and reopen."));
        assert_eq!(RESTART_MESSAGE.matches(". ").count() + 1, 3, "three short sentences");
    }

    #[test]
    fn only_app_webviews_are_reported() {
        assert!(is_app_webview("main") && is_app_webview("agents-dock"));
        assert!(!is_app_webview("browser-guest") && !is_app_webview(""));
    }
}
