//! Early desktop startup: the database opened on its own thread, the workspace window built
//! before the run loop (macOS), deferred and background startup work, and boot tracing.

use super::*;

/// Before AppKit starts, register a process-local default that keeps its
/// `NSAutoFillHeuristicController` from launching the ~9.7 MB
/// `SafariPlatformSupport.Helper` XPC service. The coding workspace has no password or
/// credit-card AutoFill fields. Normal text input, IME, dead keys, selection, and copy/paste
/// still work. Registration leaves on-disk preferences and explicit overrides intact.
#[cfg(target_os = "macos")]
pub(crate) fn disable_text_input_autofill_default() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{ns_string, NSDictionary, NSNumber, NSUserDefaults};

    objc2::rc::autoreleasepool(|_| {
        let disabled = NSNumber::new_bool(false);
        let registration = NSDictionary::<_, AnyObject>::from_slices(
            &[ns_string!("NSEnableTextInputContextBasedAutoFill")],
            &[&disabled],
        );
        // SAFETY: The dictionary's key is an NSString and its value is a property-list NSNumber.
        unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&registration) };
    });
}

#[cfg(all(test, target_os = "macos"))]
mod autofill_tests {
    use super::disable_text_input_autofill_default;
    use objc2_foundation::{ns_string, NSNumber, NSRegistrationDomain, NSUserDefaults};

    #[test]
    fn registers_text_input_autofill_as_disabled() {
        objc2::rc::autoreleasepool(|_| {
            let key = ns_string!("NSEnableTextInputContextBasedAutoFill");
            let defaults = NSUserDefaults::standardUserDefaults();
            let previous = defaults.objectForKey(key);

            disable_text_input_autofill_default();

            // SAFETY: This is Foundation's NSString constant for the registration domain.
            let registration = defaults.volatileDomainForName(unsafe { NSRegistrationDomain });
            let value = registration
                .objectForKey(key)
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .expect("the registration domain should contain the AutoFill default");
            assert!(!value.boolValue());
            if previous.is_none() {
                assert!(!defaults.boolForKey(key));
            }
        });
    }
}

/// The database file in the app data folder. The name predates PandaCode; upgrades reuse it.
pub(crate) const DATABASE_FILE: &str = "kingcode.sqlite3";

/// The desktop's database, being opened on a background thread (`open_store_early`).
pub(crate) type EarlyStore = (PathBuf, std::thread::JoinHandle<Result<Store>>);
pub(crate) static EARLY_STORE: Mutex<Option<EarlyStore>> = Mutex::new(None);

/// Opens (and on a first launch creates and migrates) the database on its own thread while
/// the main thread builds the window and AppKit finishes launching; `setup_common` takes it.
/// Called only once the single-instance plugin has let this process go on: opening settles
/// the previous run's interrupted tasks, which a second launch must never do. The folder is
/// Tauri's app data dir (the platform data dir plus the bundle identifier).
pub(crate) fn open_store_early(identifier: &str) {
    let Some(dir) = dirs::data_dir().map(|data| data.join(identifier)) else { return };
    let file = dir.join(DATABASE_FILE);
    let opening = file.clone();
    let spawned = std::thread::Builder::new().name("store-open".into()).spawn(move || {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Store::open(&opening)
    });
    match spawned {
        Ok(handle) => {
            if let Ok(mut early) = EARLY_STORE.lock() {
                *early = Some((file, handle));
            }
        }
        Err(error) => eprintln!("PandaCode: could not open the database early: {error}"),
    }
}

/// The early-opened database for `file`, waiting for it if still opening. None when there is
/// none (or it was for another file, or its thread died), so the caller opens it itself.
pub(crate) fn take_early_store(file: &std::path::Path) -> Option<Result<Store>> {
    let (early_file, handle) = EARLY_STORE.lock().ok()?.take()?;
    let opened = handle.join().ok();
    opened.filter(|_| early_file == file)
}

/// How long background services wait after setup: the window's first load and
/// `bootstrap_state` read finish well within it on a warm launch.
pub(crate) const DEFERRED_STARTUP: std::time::Duration = std::time::Duration::from_millis(450);

/// Runs `work` on the blocking pool `DEFERRED_STARTUP` after setup, unless shutdown has begun.
pub(crate) fn defer_startup(app: &tauri::AppHandle, name: &'static str, work: impl FnOnce(tauri::AppHandle) + Send + 'static) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DEFERRED_STARTUP).await;
        if app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0 {
            return;
        }
        if let Err(error) = tauri::async_runtime::spawn_blocking(move || {
            if app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0 {
                return;
            }
            work(app);
        })
        .await
        {
            eprintln!("PandaCode: {name} failed to start: {error}");
        }
    });
}

/// Startup housekeeping that must not hold the window back.
pub(crate) fn background_startup(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(work) {
        eprintln!("PandaCode: could not start {name}: {error}");
    }
}

/// macOS: builds the workspace window before the run loop starts, so WebKit launches its web
/// content process and loads the page while AppKit finishes launching, instead of after it
/// (Tauri builds config windows on `Ready`). The single-instance plugin has already handed a
/// second launch to the running app by now. The app menu (Tauri's default with our Quit) waits
/// for the first frame (`app_menu::install`), so AppKit does not customize it in `finishLaunching`.
#[cfg(target_os = "macos")]
pub(crate) fn open_main_window_early(app: &tauri::App) {
    if let Some(config) = app.config().app.windows.iter().find(|window| window.label == "main") {
        let config = tauri::utils::config::WindowConfig { create: true, ..config.clone() };
        let built = tauri::WebviewWindowBuilder::from_config(app.handle(), &config).and_then(|builder| {
            // Hide the NSWindow until its overlay owns the keyboard. Keep the WKWebView
            // attached and navigating, with Wry's initial first-responder assignment off.
            let builder = builder.visible(false).focused(false)
                .initialization_script("window.__pandacodeNativeBoot = true;");
            match local_webview_configuration() {
                Some(configuration) => builder.with_webview_configuration(configuration).build(),
                None => builder.build(),
            }
        });
        match built {
            Ok(window) => {
                if let Err(error) = boot_composer::install_and_show(&window) {
                    eprintln!("Native launch composer unavailable: {error}");
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            Err(error) => crash_guard::desktop_startup_failed(&format!("The PandaCode window could not be opened: {error}")),
        }
    }
    boot_mark("window");
}

/// WebKit's shared process pool (`+[WKProcessPool _sharedProcessPool]`, SPI), when this WebKit has it.
#[cfg(target_os = "macos")]
pub(crate) fn shared_process_pool() -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    let class = objc2::runtime::AnyClass::get(c"WKProcessPool")?;
    // SAFETY: NSObject's class `respondsToSelector:`, then the class method it confirmed, which
    // takes no arguments and returns the (autoreleased) shared pool.
    unsafe {
        let available: bool = objc2::msg_send![class, respondsToSelector: objc2::sel!(_sharedProcessPool)];
        if !available {
            return None;
        }
        objc2::msg_send![class, _sharedProcessPool]
    }
}

/// macOS: starts the workspace window's web content process now, at the top of `run()`, so its
/// launch overlaps the app's own setup instead of following the window
/// (`-[WKProcessPool _warmInitialProcess]`, SPI; the window adopts it through the same pool in
/// `local_webview_configuration`). Off by default: clean-VM A/B runs showed the warm-up making
/// cold starts less reliable and relaunch slightly slower, so it runs only with
/// `PANDACODE_WEB_PREWARM=1`. The older `PANDACODE_NO_WEB_PREWARM` is no longer read. A no-op
/// where WebKit lacks either method.
#[cfg(target_os = "macos")]
pub(crate) fn prewarm_web_content() {
    if !web_prewarm_enabled(std::env::var_os("PANDACODE_WEB_PREWARM").as_deref())
        || objc2::MainThreadMarker::new().is_none()
    {
        return;
    }
    let Some(pool) = shared_process_pool() else { return };
    // SAFETY: on the main thread; the selector is checked first and takes no arguments.
    unsafe {
        let available: bool = objc2::msg_send![&*pool, respondsToSelector: objc2::sel!(_warmInitialProcess)];
        if available {
            let _: () = objc2::msg_send![&*pool, _warmInitialProcess];
        }
    }
}

/// Whether `PANDACODE_WEB_PREWARM` asks for the WebContent warm-up: set, non-empty and not `0`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn web_prewarm_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

#[cfg(test)]
mod web_prewarm_tests {
    use super::web_prewarm_enabled;
    use std::ffi::OsStr;

    #[test]
    fn web_prewarm_is_off_unless_asked_for() {
        assert!(!web_prewarm_enabled(None));
        assert!(!web_prewarm_enabled(Some(OsStr::new(""))));
        assert!(!web_prewarm_enabled(Some(OsStr::new("0"))));
        assert!(web_prewarm_enabled(Some(OsStr::new("1"))));
    }
}

/// The workspace webview's configuration: WebKit's defaults, without the fraudulent-website
/// (Safe Browsing) check. The window is for PandaCode's own bundled pages (web links go to the
/// system browser through `open_external_url`), where the check never matches; skipping it keeps
/// the first navigation from waiting on the Safe Browsing lookup service while the app launches.
/// Main thread only.
#[cfg(target_os = "macos")]
pub(crate) fn local_webview_configuration() -> Option<objc2::rc::Retained<objc2_web_kit::WKWebViewConfiguration>> {
    let mtm = objc2::MainThreadMarker::new()?;
    // SAFETY: plain WebKit accessors made on the main thread (`mtm`); `setProcessPool:` is
    // public API taking the WKProcessPool `shared_process_pool` returned.
    unsafe {
        let configuration = objc2_web_kit::WKWebViewConfiguration::new(mtm);
        configuration.preferences().setFraudulentWebsiteWarningEnabled(false);
        // The shared pool, so the window adopts a process `prewarm_web_content` warmed (when on).
        if let Some(pool) = shared_process_pool() {
            let _: () = objc2::msg_send![&*configuration, setProcessPool: &*pool];
        }
        Some(configuration)
    }
}

/// Launch timing, only with `PANDACODE_BOOT_TRACE` set: wall-clock marks (ms since the Unix
/// epoch) to stderr, so a launch can be broken down from `open` to the first usable frame.
pub(crate) fn boot_trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PANDACODE_BOOT_TRACE").is_some_and(|v| !v.is_empty() && v != "0"))
}

pub fn boot_mark(name: &str) {
    if boot_trace_on() {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
        eprintln!("[boot] {ms:.1} rust:{name}");
    }
}

/// The main window has drawn its first usable frame: the app menu and the menu bar item are
/// built now, off the path to it. `marks` are the page's launch marks (epoch ms), printed for
/// boot traces.
#[tauri::command]
pub(crate) fn boot_painted(app: tauri::AppHandle, marks: Vec<(String, f64)>) {
    if boot_trace_on() {
        for (name, ms) in marks.iter().take(64) {
            eprintln!("[boot] {ms:.1} js:{}", name.chars().take(64).collect::<String>());
        }
    }
    #[cfg(target_os = "macos")]
    app_menu::install(&app);
    start_tray(&app);
}
