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

/// Desktop only, managed before the single-instance plugin can call Show.
/// One atomic keeps registration, pending Show, retry and shutdown indivisible.
pub(crate) struct StartupMain {
    phase: AtomicU8,
    menus_started: AtomicBool,
}

impl StartupMain {
    const LAUNCHING: u8 = 0;
    const SHOW_PENDING: u8 = 1;
    const READY: u8 = 2;
    const KEEP_EDITING: u8 = 3;
    const SHUTDOWN: u8 = 4;

    pub(crate) fn launching() -> Self {
        Self { phase: AtomicU8::new(Self::LAUNCHING), menus_started: AtomicBool::new(false) }
    }

    /// Only a ready desktop may look up or rebuild the workspace.
    pub(crate) fn request_show(&self) -> bool {
        matches!(self.phase.fetch_max(Self::SHOW_PENDING, Ordering::AcqRel), Self::READY | Self::KEEP_EDITING)
    }

    /// Returns true once if one or more launches asked to focus the window.
    pub(crate) fn registered(&self) -> bool {
        self.phase.fetch_max(Self::READY, Ordering::AcqRel) == Self::SHOW_PENDING
    }

    pub(crate) fn can_attach(&self) -> bool {
        self.phase.load(Ordering::Acquire) == Self::READY
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn keep_editing(&self, install: impl FnOnce()) {
        if self.phase.compare_exchange(Self::READY, Self::KEEP_EDITING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            install();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn retry_workspace_on_show(&self, schedule: impl FnOnce(Attach)) {
        if self.phase.compare_exchange(Self::KEEP_EDITING, Self::READY, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            schedule(Attach::Default);
        }
    }

    /// Claim installation only on the main thread. A fallback queued while the
    /// dialog is open must not preempt Keep Editing's synchronous installation.
    pub(crate) fn install_menus_once(&self, menu: impl FnOnce(), tray: impl FnOnce()) {
        if !self.menus_started.swap(true, Ordering::AcqRel) {
            menu();
            tray();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn protects_native_editor(&self, has_webview: bool, draft: &boot_composer::LaunchDraft) -> bool {
        // The editor accepts text from first paint, before the menus exist, and
        // attaching WebKit only starts the handoff: protect it until the page saves it.
        // The Dock can reopen a kept editor even when tray setup failed.
        draft.pending() || (!has_webview && self.menus_started.load(Ordering::Acquire))
    }

    fn shutdown(&self) {
        self.phase.store(Self::SHUTDOWN, Ordering::Release);
    }
}

pub(crate) fn stop_main_window(app: &tauri::AppHandle) {
    if let Some(main) = app.try_state::<StartupMain>() {
        main.shutdown();
        workspace_page_gone(app);
    }
}

/// Tao keeps its own content view and applies the configured overlay title bar
/// and maintains its traffic-light inset after launch. Wry adds
/// a child to that view later, without replacing the window or its responder.
#[cfg(target_os = "macos")]
pub(crate) fn open_main_window_early(app: &tauri::App) {
    let Some(config) = app.config().app.windows.iter().find(|window| window.label == "main") else {
        crash_guard::desktop_startup_failed(&"Missing workspace window configuration.");
    };
    let window = tauri::window::WindowBuilder::from_config(app.handle(), config)
        .and_then(|builder| builder.visible(false).focused(false).build())
        .unwrap_or_else(|error| crash_guard::desktop_startup_failed(&format!("The PandaCode window could not be opened: {error}")));
    install_workspace_events(app.handle(), &window);
    if let Err(error) = boot_composer::install_and_show(&window) {
        eprintln!("Native launch composer unavailable: {error}");
        let _ = window.show();
        let _ = window.set_focus();
    }
    boot_mark("window_shown");
    tray::main_window_ready(app.handle());
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attach {
    Configured,
    Default,
    Ask,
    Stop,
}

#[cfg(any(target_os = "macos", test))]
impl Attach {
    fn next(self, attached: bool, shutting_down: bool) -> Self {
        if attached || shutting_down {
            return Self::Stop;
        }
        match self {
            Self::Configured => Self::Default,
            Self::Default => Self::Ask,
            Self::Ask | Self::Stop => Self::Stop,
        }
    }
}

/// The run loop can now dispatch input. Wry must still construct WKWebView on
/// the main thread, so give AppKit one display frame to present the editor
/// and service pending input first. Never run this inline in Tauri setup.
#[cfg(target_os = "macos")]
pub(crate) fn schedule_workspace(app: &tauri::AppHandle, attempt: Attach) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let delay = if attempt == Attach::Configured { 16 } else { 250 };
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        if !app.state::<StartupMain>().can_attach() {
            return;
        }
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || attach_workspace(&handle, attempt)) {
            eprintln!("Could not schedule the workspace: {error}");
        }
    });
}

#[cfg(target_os = "macos")]
fn attach_workspace(app: &tauri::AppHandle, attempt: Attach) {
    // Exit can also arrive while the callback waits in the main queue.
    let stopping = || !app.state::<StartupMain>().can_attach() || app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0;
    if stopping() || app.get_webview("main").is_some() {
        return;
    }
    let Some(window) = app.get_window("main") else { return };
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else { return };
    boot_mark("wk_attach_start");
    let token = uuid::Uuid::new_v4().to_string();
    let mut builder = tauri::webview::WebviewBuilder::from_config(config)
        .focused(false)
        .auto_resize()
        .initialization_script(format!("window.__pandacodeNativeBoot = true; window.__pandacodeBootToken = '{token}';"));
    if attempt == Attach::Configured {
        if let Some(configuration) = local_webview_configuration() {
            builder = builder.with_webview_configuration(configuration);
        }
    }
    // Sample size on the main thread immediately before adding the child. The
    // user may already have resized the window. A sole same-label child is a
    // WebviewWindow for Tauri IPC, capabilities and get_webview_window.
    let result = window.inner_size().and_then(|size| {
        window.add_child(builder, tauri::LogicalPosition::new(0, 0), size)
    });
    match result {
        Ok(webview) => {
            let handle = app.clone();
            if let Err(error) = webview.with_webview(move |platform| boot_composer::attach(platform, handle, token)) {
                eprintln!("Could not connect the launch editor: {error}");
            }
            if let Some(main) = app.get_webview_window("main") {
                setup_workspace_appearance(&main);
            }
            boot_mark("wk_attach_done");
        }
        Err(error) => {
            eprintln!("Could not attach the workspace: {error}");
            match attempt.next(app.get_webview("main").is_some(), stopping()) {
                Attach::Default => schedule_workspace(app, Attach::Default),
                Attach::Ask => {
                    // The NSWindow still owns the editable draft. Do not tear it
                    // down or start its handoff timeout until WebKit exists.
                    let result = rfd::MessageDialog::new()
                        .set_title("PandaCode could not open the workspace")
                        .set_description("Your draft is still in the window. Retry now, or keep editing and click PandaCode in the Dock to retry later.")
                        .set_buttons(rfd::MessageButtons::OkCancelCustom("Retry".into(), "Keep Editing".into()))
                        .show();
                    if matches!(result, rfd::MessageDialogResult::Custom(ref label) if label == "Retry") || result == rfd::MessageDialogResult::Ok {
                        schedule_workspace(app, Attach::Default);
                    } else {
                        app.state::<StartupMain>().keep_editing(|| install_desktop_menus(app));
                    }
                }
                _ => {}
            }
        }
    }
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

/// The first mark comes from main.rs before desktop dispatch. Keep epoch ms
/// for correlation with JS, and use Instant for elapsed time across clock changes.
fn boot_origin() -> Option<std::time::Instant> {
    static ORIGIN: std::sync::OnceLock<Option<std::time::Instant>> = std::sync::OnceLock::new();
    *ORIGIN.get_or_init(|| {
        (std::env::var_os("PANDACODE_BOOT_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(std::time::Instant::now)
    })
}

pub(crate) fn boot_trace_on() -> bool {
    boot_origin().is_some()
}

fn boot_line(name: &str, epoch_ms: f64, elapsed: std::time::Duration) -> String {
    format!("[boot] {epoch_ms:.1} rust:{name} +{:.3}ms", elapsed.as_secs_f64() * 1000.0)
}

pub fn boot_mark(name: &str) {
    if let Some(origin) = boot_origin() {
        let elapsed = origin.elapsed();
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
        eprintln!("{}", boot_line(name, ms, elapsed));
    }
}

#[cfg(test)]
mod boot_tests {
    use super::*;

    #[test]
    fn shutdown_cancels_queued_attachment_and_cannot_be_undone_by_a_late_registration() {
        let main = StartupMain::launching();
        assert!(!main.can_attach());
        assert!(!main.registered());
        assert!(main.can_attach());
        main.shutdown();
        let mut attempts = 0;
        for _ in [Attach::Configured, Attach::Default] {
            if main.can_attach() {
                attempts += 1;
            }
        }
        assert_eq!(attempts, 0);
        assert!(!main.request_show());

        let pending = StartupMain::launching();
        assert!(!pending.request_show());
        pending.shutdown();
        assert!(!pending.registered());
        assert!(!pending.can_attach());
        assert!(!pending.request_show());
    }

    #[test]
    fn keep_editing_retries_the_default_once_on_show_unless_stopped() {
        let main = StartupMain::launching();
        assert!(!main.registered());
        let mut scheduled = Vec::new();
        main.keep_editing(|| {});
        assert!(!main.can_attach(), "wait for Show");
        assert!(main.request_show());
        main.retry_workspace_on_show(|attempt| scheduled.push(attempt));
        assert_eq!(scheduled, [Attach::Default]);
        assert!(main.can_attach());
        assert!(main.request_show());
        main.retry_workspace_on_show(|_| panic!("duplicate retry"));

        // Another failed attempt can offer Keep Editing again. Shutdown
        // wins even over a Show that already looked up the window.
        main.keep_editing(|| {});
        assert!(main.request_show());
        main.shutdown();
        assert!(!main.request_show());
        main.retry_workspace_on_show(|_| panic!("retry after shutdown"));
        main.keep_editing(|| panic!("late dialog resurrected the editor"));
        assert!(!main.can_attach());
    }

    #[test]
    fn elapsed_time_survives_a_backward_wall_clock_jump() {
        use std::time::Duration;
        assert_eq!(boot_line("main", 1000.0, Duration::ZERO), "[boot] 1000.0 rust:main +0.000ms");
        assert_eq!(boot_line("window_shown", 700.0, Duration::from_micros(123456)), "[boot] 700.0 rust:window_shown +123.456ms");
    }

    #[test]
    fn attach_falls_back_once_then_asks_and_never_duplicates_or_reopens_on_exit() {
        use Attach::*;
        assert_eq!(Configured.next(false, false), Default);
        assert_eq!(Default.next(false, false), Ask);
        for step in [Configured, Default, Ask, Stop] {
            assert_eq!(step.next(true, false), Stop);
            assert_eq!(step.next(false, true), Stop);
        }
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
    install_desktop_menus(&app);
}
