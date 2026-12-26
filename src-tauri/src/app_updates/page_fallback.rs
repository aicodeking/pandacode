//! The update check of last resort. The normal check is a timer in the page
//! (`src/app-updates.ts`), so a release whose page never starts could never find its own fix.
//! When the main page has not drawn its first usable frame (`boot_painted`) after two minutes in
//! view, Rust checks the same endpoint once, asks in a native dialog and installs through
//! [`InstallClaim`]. The page becoming ready ends the wait and the check for this launch; once the
//! dialog is shown, the user's answer holds whatever the page does.

use super::{apply_check, checks, claim, install_supported_now, phone_download, read, update, InstallClaim, Owner};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::Manager;
use tokio::sync::watch;

/// How long the page may stay unready while the user can see its window.
const PATIENCE: Duration = Duration::from_secs(120);
/// How often the window is looked at until then, and while it is hidden.
const STEP: Duration = Duration::from_secs(5);
/// The updater sets no limit of its own on the manifest request.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a question to the main thread may wait: a hung main thread must not hang the check.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

const BUSY: &str = "Agents are still running, so PandaCode did not install the update. Quit and open PandaCode when they are done to be asked again.";
const UPDATING: &str = "PandaCode is already installing an update.";
const TYPED: &str = "You typed a message after PandaCode asked about the update, so it was not installed: restarting would have lost that text. Copy it somewhere safe, then quit and open PandaCode to be asked again.";
const NOTHING: &str = "The update is no longer available.";

static READY: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::channel(false).0);

/// The main page drew its first usable frame. Stays true for this launch, also after a reload.
pub(crate) fn page_ready() {
    READY.send_replace(true);
}

/// What the check needs from the app, so tests can drive it without a window or a network.
trait Host: Sync {
    type Package: Send;
    /// Whether the page could be drawing now: a hidden window paints no frame.
    fn in_view(&self) -> impl Future<Output = bool> + Send;
    /// Whether the user's setting and this copy allow a check.
    fn allowed(&self) -> bool;
    fn check(&self) -> impl Future<Output = Result<Option<String>, String>> + Send;
    fn ask(&self, message: &str) -> impl Future<Output = bool> + Send;
    /// Whether the native launch editor or the page holds typed text that a restart would lose.
    fn unsent(&self) -> impl Future<Output = bool> + Send;
    fn quitting(&self) -> bool;
    fn busy(&self) -> bool;
    fn download(&self) -> impl Future<Output = Result<Self::Package, String>> + Send;
    fn install(&self, package: Self::Package) -> impl Future<Output = Result<(), String>> + Send;
    /// Says why an install the user asked for did not happen.
    fn tell(&self, message: &str);
}

fn offer(version: &str, unsent: bool) -> String {
    let warning = if unsent { " Your unsent text will be lost if you install it now." } else { "" };
    format!("PandaCode's window did not finish loading. Version {version} is available.{warning}")
}

async fn watch_page(host: &impl Host, mut ready: watch::Receiver<bool>) {
    let found = tokio::select! {
        biased;
        _ = ready.wait_for(|ready| *ready) => None,
        found = check_without_page(host) => found,
    };
    let Some(version) = found else { return };
    // The page can become ready just as the check ends. A statement of its own: the borrow locks
    // the channel, so it must not last while the dialog is open.
    if *ready.borrow() {
        return;
    }
    let warned = host.unsent().await;
    if !host.ask(&offer(&version, warned)).await {
        return;
    }
    if let Err(message) = install_when_idle(host, warned).await {
        eprintln!("PandaCode {version} was not installed: {message}");
        host.tell(&message);
    }
}

/// The version to offer, once the page has had its time.
async fn check_without_page(host: &impl Host) -> Option<String> {
    let mut unready = Duration::ZERO;
    let mut in_view = host.in_view().await;
    while unready < PATIENCE {
        tokio::time::sleep(STEP).await;
        let still = host.in_view().await;
        if in_view && still {
            unready += STEP;
        }
        in_view = still;
    }
    if !host.allowed() {
        return None;
    }
    host.check().await.unwrap_or_else(|error| {
        eprintln!("PandaCode's window did not finish loading, and the update check failed: {error}");
        None
    })
}

/// `warned`: the user knows that unsent text goes. Text they were not told about stops the install.
async fn install_when_idle(host: &impl Host, warned: bool) -> Result<(), String> {
    if !may_install(host, warned).await? {
        return Ok(());
    }
    let package = host.download().await?;
    // All of it can change during the download; dropping the package releases its claim.
    if !may_install(host, warned).await? {
        return Ok(());
    }
    host.install(package).await
}

/// False when the app is quitting, which needs no explanation. That and the agents are asked last,
/// with no wait between the answer and what follows.
async fn may_install(host: &impl Host, warned: bool) -> Result<bool, String> {
    let typed = !warned && host.unsent().await;
    if host.quitting() {
        return Ok(false);
    }
    if host.busy() {
        return Err(BUSY.to_owned());
    }
    if typed { Err(TYPED.to_owned()) } else { Ok(true) }
}

/// The answer `ask` gets sent from the main thread, or `unknown` when it could not ask (false),
/// the question was dropped or no answer came within [`ANSWER_LIMIT`].
async fn from_main_thread<T: Send + 'static>(unknown: T, ask: impl FnOnce(tokio::sync::oneshot::Sender<T>) -> bool) -> T {
    let (answer, seen) = tokio::sync::oneshot::channel();
    if !ask(answer) {
        return unknown;
    }
    match tokio::time::timeout(ANSWER_LIMIT, seen).await {
        Ok(Ok(answer)) => answer,
        _ => unknown,
    }
}

struct Desktop {
    app: tauri::AppHandle,
    setting: Option<PathBuf>,
}

impl Desktop {
    async fn manifest(&self) -> Result<Option<tauri_plugin_updater::Update>, String> {
        use tauri_plugin_updater::UpdaterExt;
        let updater = self.app.updater_builder().timeout(CHECK_TIMEOUT).build().map_err(|e| e.to_string())?;
        updater.check().await.map_err(|e| e.to_string())
    }

    async fn fetch(&self) -> Result<(tauri_plugin_updater::Update, Vec<u8>), String> {
        // The dialog can stay open for hours: ask again for the release it installs.
        let update = self.manifest().await?.ok_or(NOTHING)?;
        let progress = tokio::sync::Notify::new();
        let transfer = async {
            update.download(|size, _| if size > 0 { progress.notify_one() }, || {}).await.map_err(|e| e.to_string())
        };
        let bytes = phone_download(&progress, transfer).await?;
        Ok((update, bytes))
    }
}

impl Host for Desktop {
    type Package = (InstallClaim, tauri_plugin_updater::Update, Vec<u8>);

    async fn in_view(&self) -> bool {
        let app = self.app.clone();
        from_main_thread(false, |answer| {
            self.app.run_on_main_thread(move || {
                let _ = answer.send(app.get_window("main").is_some_and(|window| can_paint(&window)));
            }).is_ok()
        }).await
    }

    fn allowed(&self) -> bool {
        let updating = read(|state| state.restarting() || state.desktop_busy);
        !self.quitting() && !updating && !self.setting.as_deref().is_some_and(updates_off) && install_supported_now()
    }

    async fn check(&self) -> Result<Option<String>, String> {
        match checks().run(self.manifest()).await {
            Some(found) => {
                let outcome = found.map(|found| found.map(|found| found.version));
                let current = self.app.package_info().version.to_string();
                update(|state| apply_check(state, &current, outcome.clone()));
                outcome
            }
            // A phone's check ended while this one waited: use its answer.
            None => read(|state| state.error.clone().map_or_else(|| Ok(state.pending.clone()), Err)),
        }
    }

    async fn ask(&self, message: &str) -> bool {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let (answer, answered) = tokio::sync::oneshot::channel();
        self.app
            .dialog()
            .message(message)
            .title("PandaCode")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom("Install and restart".into(), "Not now".into()))
            .show(move |install| {
                let _ = answer.send(install);
            });
        answered.await.unwrap_or(false)
    }

    /// Only macOS has the native launch editor. No answer from the main thread counts as text.
    #[cfg(target_os = "macos")]
    async fn unsent(&self) -> bool {
        use crate::boot_composer::{kept_text, LAUNCH_DRAFT};
        let app = self.app.clone();
        from_main_thread(true, |answer| {
            self.app.run_on_main_thread(move || {
                let _ = answer.send(LAUNCH_DRAFT.unsent(|key| kept_text(key, || app.get_window("main"))));
            }).is_ok()
        }).await
    }

    /// Elsewhere the boot prompt's text cannot be read without the page: it may hold some, so the
    /// offer warns that it goes, once, and the install still goes ahead when accepted.
    #[cfg(not(target_os = "macos"))]
    async fn unsent(&self) -> bool {
        true
    }

    fn quitting(&self) -> bool {
        quitting(&self.app)
    }

    fn busy(&self) -> bool {
        // A poisoned registry is never taken for idle.
        !crate::run_requests::lock_agents(&self.app.state::<crate::AppState>().agents).is_ok_and(|agents| agents.is_empty())
    }

    async fn download(&self) -> Result<Self::Package, String> {
        let guard = claim(Owner::Desktop).ok_or(UPDATING)?;
        match self.fetch().await {
            Ok((update, bytes)) => Ok((guard, update, bytes)),
            Err(error) => {
                guard.fail(&error);
                Err(error)
            }
        }
    }

    async fn install(&self, (guard, update, bytes): Self::Package) -> Result<(), String> {
        let app = self.app.clone();
        crate::blocking(move || {
            // A quit can begin while this waits for a thread.
            if quitting(&app) { Ok(()) } else { guard.install(app, &update, &bytes) }
        }).await
    }

    fn tell(&self, message: &str) {
        use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
        self.app.dialog().message(message).title("PandaCode was not updated").kind(MessageDialogKind::Warning).show(|_| {});
    }
}

fn quitting(app: &tauri::AppHandle) -> bool {
    app.state::<crate::AppState>().shutdown.load(Ordering::SeqCst) != 0
}

/// Main thread only. WebKit draws no frame for a window that is hidden, minimized, fully covered
/// or on a locked screen.
#[cfg(target_os = "macos")]
fn can_paint(window: &tauri::Window) -> bool {
    use objc2_app_kit::{NSWindow, NSWindowOcclusionState};
    let Ok(native) = window.ns_window() else { return false };
    // SAFETY: Tauri's live NSWindow, used at once on the main thread.
    unsafe { native.cast::<NSWindow>().as_ref() }
        .is_some_and(|native| native.isVisible() && native.occlusionState().contains(NSWindowOcclusionState::Visible))
}

/// Other systems do not say whether a window is covered; the focused one is in view.
#[cfg(not(target_os = "macos"))]
fn can_paint(window: &tauri::Window) -> bool {
    window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(true) && window.is_focused().unwrap_or(false)
}

/// The page keeps the update setting in its local storage, which Rust cannot read. It sends the
/// setting with everything it publishes, and this file keeps it for a launch without a page.
const SETTING_FILE: &str = "update-mode";
static SETTING: Mutex<Option<PathBuf>> = Mutex::new(None);
static SAVED: Mutex<Option<String>> = Mutex::new(None);

/// Keeps the setting the page sent, writing only when it changed.
pub(crate) fn remember_setting(mode: &str) {
    let Some(file) = SETTING.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let mut saved = SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if saved.as_deref() == Some(mode) {
        return;
    }
    match save_setting(&file, mode) {
        Ok(()) => *saved = Some(mode.to_owned()),
        Err(error) => eprintln!("Could not save the update setting: {error}"),
    }
}

fn save_setting(file: &Path, mode: &str) -> std::io::Result<()> {
    if !matches!(mode, "automatic" | "notify" | "off") {
        return Err(std::io::Error::other("unknown update setting"));
    }
    if std::fs::read_to_string(file).is_ok_and(|kept| kept == mode) {
        return Ok(());
    }
    let dir = file.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    crate::secret_store::write_staged_atomic(dir, SETTING_FILE, mode.as_bytes())
}

/// Only a saved Off counts: with nothing saved the app's default, Automatic, holds.
fn updates_off(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|mode| mode == "off")
}

/// Desktop launch only; `serve` never calls this.
pub(crate) fn start(app: &tauri::AppHandle) {
    let setting = app.path().app_data_dir().ok().map(|dir| dir.join(SETTING_FILE));
    *SETTING.lock().unwrap_or_else(|e| e.into_inner()) = setting.clone();
    let host = Desktop { app: app.clone(), setting };
    tauri::async_runtime::spawn(async move { watch_page(&host, READY.subscribe()).await });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use tokio::time::{advance, Instant};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Step {
        Wait,
        Check,
        /// The check has its answer; the dialog is not shown yet.
        Checked,
        Ask,
        Download,
    }

    struct Fake {
        page: watch::Sender<bool>,
        /// The step in which the page becomes ready, if it does.
        ready_in: Option<Step>,
        in_view: AtomicBool,
        allowed: bool,
        found: Result<Option<String>, String>,
        check_takes: Duration,
        answer: bool,
        /// Agents run from this many `busy` questions on.
        busy_from: usize,
        /// Text is typed from this many `unsent` questions on.
        unsent_from: usize,
        unsent_asked: AtomicUsize,
        /// The app starts to quit in this step.
        quits_in: Option<Step>,
        quitting: AtomicBool,
        busy_asked: AtomicUsize,
        checks: AtomicUsize,
        prompts: Mutex<Vec<String>>,
        installs: AtomicUsize,
        told: Mutex<Vec<String>>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                page: watch::channel(false).0,
                ready_in: None,
                in_view: AtomicBool::new(true),
                allowed: true,
                found: Ok(Some("2".into())),
                check_takes: Duration::ZERO,
                answer: true,
                busy_from: usize::MAX,
                unsent_from: usize::MAX,
                unsent_asked: AtomicUsize::new(0),
                quits_in: None,
                quitting: AtomicBool::new(false),
                busy_asked: AtomicUsize::new(0),
                checks: AtomicUsize::new(0),
                prompts: Mutex::default(),
                installs: AtomicUsize::new(0),
                told: Mutex::default(),
            }
        }
    }

    impl Fake {
        /// Makes the page ready if this is its step, and lets the watcher see that before going on.
        async fn step(&self, step: Step) {
            if self.quits_in == Some(step) {
                self.quitting.store(true, Ordering::SeqCst);
            }
            if self.ready_in == Some(step) {
                self.page.send_replace(true);
                tokio::task::yield_now().await;
            }
        }
        /// Checks, prompts and installs so far.
        fn counts(&self) -> (usize, usize, usize) {
            (self.checks.load(Ordering::SeqCst), self.prompts.lock().unwrap().len(), self.installs.load(Ordering::SeqCst))
        }
    }

    impl Host for Fake {
        type Package = ();
        async fn in_view(&self) -> bool {
            self.step(Step::Wait).await;
            self.in_view.load(Ordering::SeqCst)
        }
        fn allowed(&self) -> bool {
            self.allowed
        }
        async fn check(&self) -> Result<Option<String>, String> {
            self.checks.fetch_add(1, Ordering::SeqCst);
            self.step(Step::Check).await;
            tokio::time::sleep(self.check_takes).await;
            if self.ready_in == Some(Step::Checked) {
                self.page.send_replace(true);
            }
            self.found.clone()
        }
        async fn ask(&self, message: &str) -> bool {
            self.prompts.lock().unwrap().push(message.into());
            self.step(Step::Ask).await;
            self.answer
        }
        async fn unsent(&self) -> bool {
            self.unsent_asked.fetch_add(1, Ordering::SeqCst) >= self.unsent_from
        }
        fn quitting(&self) -> bool {
            self.quitting.load(Ordering::SeqCst)
        }
        fn busy(&self) -> bool {
            self.busy_asked.fetch_add(1, Ordering::SeqCst) >= self.busy_from
        }
        async fn download(&self) -> Result<(), String> {
            self.step(Step::Download).await;
            Ok(())
        }
        async fn install(&self, _: ()) -> Result<(), String> {
            self.installs.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn tell(&self, message: &str) {
            self.told.lock().unwrap().push(message.into());
        }
    }

    /// Runs the whole check with a page that never becomes ready.
    async fn never_ready(fake: Fake) -> Fake {
        watch_page(&fake, fake.page.subscribe()).await;
        fake
    }

    /// Runs the whole check with a page that becomes ready in `step`.
    async fn ready_in(step: Step, fake: Fake) -> Fake {
        let fake = Fake { ready_in: Some(step), ..fake };
        watch_page(&fake, fake.page.subscribe()).await;
        assert!(*fake.page.borrow(), "the page became ready in {step:?}");
        fake
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_ready_before_the_dialog_ends_the_wait_and_the_check() {
        for (step, checks) in [(Step::Wait, 0), (Step::Check, 1), (Step::Checked, 1)] {
            let fake = ready_in(step, Fake::default()).await;
            assert_eq!(fake.counts(), (checks, 0, 0), "{step:?}");
            assert!(fake.told.lock().unwrap().is_empty(), "{step:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepted_install_goes_on_when_the_page_becomes_ready() {
        for step in [Step::Ask, Step::Download] {
            let fake = ready_in(step, Fake::default()).await;
            assert_eq!(fake.counts(), (1, 1, 1), "{step:?}");
            assert!(fake.told.lock().unwrap().is_empty(), "{step:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_accepted_install_that_cannot_happen_says_why_with_the_page_ready() {
        for (step, busy_from) in [(Step::Ask, 0), (Step::Download, 1)] {
            let fake = ready_in(step, Fake { busy_from, ..Fake::default() }).await;
            assert_eq!(fake.counts(), (1, 1, 0), "{step:?}");
            assert_eq!(*fake.told.lock().unwrap(), [BUSY], "{step:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_declined_install_stays_declined_when_the_page_becomes_ready() {
        let fake = ready_in(Step::Ask, Fake { answer: false, ..Fake::default() }).await;
        assert_eq!(fake.counts(), (1, 1, 0));
        assert!(fake.told.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_ready_in_time_means_no_check() {
        let (fake, page) = (Fake::default(), watch::channel(false).0);
        let ready = async {
            tokio::time::sleep(PATIENCE - Duration::from_secs(1)).await;
            page.send_replace(true);
            tokio::time::sleep(PATIENCE * 3).await;
        };
        tokio::join!(watch_page(&fake, page.subscribe()), ready);
        assert_eq!(fake.counts(), (0, 0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_never_starts_gets_one_check_and_one_prompt_after_two_minutes() {
        let start = Instant::now();
        let fake = never_ready(Fake { answer: false, ..Fake::default() }).await;
        assert_eq!(start.elapsed().as_secs(), 120);
        advance(PATIENCE * 3).await;
        assert_eq!(fake.counts(), (1, 1, 0));
        assert_eq!(*fake.prompts.lock().unwrap(), ["PandaCode's window did not finish loading. Version 2 is available."]);
        assert!(fake.told.lock().unwrap().is_empty());
        // Install and restart installs once.
        assert_eq!(never_ready(Fake::default()).await.counts(), (1, 1, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_ready_while_the_check_runs_means_no_prompt() {
        let (fake, page) = (Fake { check_takes: Duration::from_secs(20), ..Fake::default() }, watch::channel(false).0);
        let ready = async {
            tokio::time::sleep(PATIENCE + Duration::from_secs(10)).await;
            assert_eq!(fake.counts(), (1, 0, 0), "the check is in flight");
            page.send_replace(true);
            tokio::time::sleep(PATIENCE).await;
        };
        tokio::join!(watch_page(&fake, page.subscribe()), ready);
        assert_eq!(fake.counts(), (1, 0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn a_hidden_window_does_not_count_until_it_is_shown() {
        let (fake, page) = (Fake { in_view: AtomicBool::new(false), ..Fake::default() }, watch::channel(false).0);
        let user = async {
            tokio::time::sleep(PATIENCE * 10 + Duration::from_secs(1)).await;
            assert_eq!(fake.counts(), (0, 0, 0));
            fake.in_view.store(true, Ordering::SeqCst);
            tokio::time::sleep(PATIENCE - STEP).await;
            assert_eq!(fake.counts(), (0, 0, 0), "a shown window gets its full time");
        };
        tokio::join!(watch_page(&fake, page.subscribe()), user);
        assert_eq!(fake.counts(), (1, 1, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn updates_off_or_a_copy_that_cannot_update_means_no_check() {
        assert_eq!(never_ready(Fake { allowed: false, ..Fake::default() }).await.counts(), (0, 0, 0));
    }

    #[test]
    fn the_saved_setting_is_read_back_and_unknown_means_the_default() {
        let dir = std::env::temp_dir().join(format!("pandacode-update-mode-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(SETTING_FILE);
        assert!(!updates_off(&file), "nothing saved");
        for (mode, off) in [("off", true), ("notify", false), ("off", true), ("automatic", false)] {
            save_setting(&file, mode).unwrap();
            assert_eq!(updates_off(&file), off, "{mode}");
        }
        save_setting(&file, "off").unwrap();
        assert!(save_setting(&file, "junk").is_err());
        assert!(updates_off(&file), "a value the page never sends changes nothing");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The signal and the start are wired in lib.rs: the main page's command, and the desktop alone.
    #[test]
    fn the_first_frame_and_the_desktop_setup_are_wired() {
        let lib = include_str!("../lib.rs");
        let main_only = lib.split_once("Browser content has no application access.").unwrap().1;
        assert!(main_only.contains("== \"boot_painted\" {\n                app_updates::page_fallback::page_ready();"));
        assert_eq!(lib.matches("page_fallback::start(").count(), 1);
        let desktop = lib.split_once("pub fn run() {").unwrap().1;
        assert!(desktop.contains("page_fallback::start("));
        assert!(!include_str!("../headless.rs").contains("page_fallback"));
    }

    #[tokio::test(start_paused = true)]
    async fn running_agents_stop_the_install_before_and_after_the_download() {
        for busy_from in [0, 1] {
            let fake = never_ready(Fake { busy_from, ..Fake::default() }).await;
            assert_eq!(fake.counts(), (1, 1, 0), "{busy_from}");
            assert_eq!(*fake.told.lock().unwrap(), [BUSY]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_update_offer_warns_about_unsent_launch_text() {
        let fake = never_ready(Fake { unsent_from: 0, ..Fake::default() }).await;
        let prompts = fake.prompts.lock().unwrap().clone();
        assert!(prompts[0].contains("Version 2 is available") && prompts[0].contains("unsent text will be lost"), "{prompts:?}");
        // Whoever accepts that gets the update.
        assert_eq!(fake.counts(), (1, 1, 1));
        assert!(fake.told.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn text_typed_after_the_question_stops_the_install() {
        // Typed while the dialog was open, or during the download.
        for unsent_from in [1, 2] {
            let fake = never_ready(Fake { unsent_from, ..Fake::default() }).await;
            assert_eq!(fake.counts(), (1, 1, 0), "{unsent_from}");
            assert!(!fake.prompts.lock().unwrap()[0].contains("lost"));
            assert_eq!(*fake.told.lock().unwrap(), [TYPED]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_that_quits_after_the_answer_installs_nothing() {
        for step in [Step::Ask, Step::Download] {
            let fake = never_ready(Fake { quits_in: Some(step), ..Fake::default() }).await;
            assert_eq!(fake.counts(), (1, 1, 0), "{step:?}");
            assert!(fake.told.lock().unwrap().is_empty(), "{step:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_or_no_update_shows_nothing() {
        for found in [Err("offline".into()), Ok(None)] {
            let fake = never_ready(Fake { found, ..Fake::default() }).await;
            assert_eq!(fake.counts(), (1, 0, 0));
            assert!(fake.told.lock().unwrap().is_empty());
        }
    }

    /// A hung main thread must not hang the check: the question ends with its safe answer.
    #[tokio::test(start_paused = true)]
    async fn a_main_thread_that_never_answers_gets_the_safe_answer_in_time() {
        let mut kept = Vec::new();
        for unknown in [false, true] {
            let start = Instant::now();
            let answer = tokio::time::timeout(ANSWER_LIMIT * 2, from_main_thread(unknown, |answer| {
                kept.push(answer);
                true
            }));
            assert_eq!(answer.await, Ok(unknown), "the question has a time limit");
            assert_eq!(start.elapsed(), ANSWER_LIMIT);
        }
        let start = Instant::now();
        assert!(!from_main_thread(false, |_| true).await, "a dropped question");
        assert!(from_main_thread(true, |_| false).await, "a main thread that cannot be asked");
        assert!(!from_main_thread(true, |answer: tokio::sync::oneshot::Sender<bool>| answer.send(false).is_ok()).await);
        assert_eq!(start.elapsed(), Duration::ZERO);
        let source = include_str!("page_fallback.rs");
        let desktop = &source[source.find("impl Host for Desktop").unwrap()..];
        let body = |name: &str| { let at = &desktop[desktop.find(name).unwrap()..]; at[..at.find("\n    }\n").unwrap()].to_owned() };
        assert!(body("async fn in_view(").contains("from_main_thread(false,"), "a window that does not answer is not in view");
        assert!(body("#[cfg(target_os = \"macos\")]\n    async fn unsent(").contains("from_main_thread(true,"), "nor does its text count as sent");
    }

    /// Off macOS the text cannot be read, so it counts as unsent: the offer warns once
    /// (`an_update_offer_warns_about_unsent_launch_text` shows that this still installs).
    #[test]
    fn text_that_cannot_be_read_counts_as_unsent() {
        let source = include_str!("page_fallback.rs");
        let desktop = &source[source.find("impl Host for Desktop").unwrap()..];
        let other = &desktop[desktop.find("#[cfg(not(target_os = \"macos\"))]\n    async fn unsent(").unwrap()..];
        assert!(other[..other.find("\n    }\n").unwrap()].ends_with("{\n        true"), "{other}");
    }
}
