//! The update check of last resort. The normal check is a timer in the page
//! (`src/app-updates.ts`), so a release whose page never starts could never find its own fix.
//! When the main page has not drawn its first usable frame (`boot_painted`) after two minutes in
//! view, Rust checks the same endpoint once, asks in a native dialog and installs through
//! [`InstallClaim`]. Until that frame the page's own updater does nothing by itself, and it installs
//! nothing while the question is open, so one of the two acts at a time. The page becoming ready ends
//! the wait and the check for this launch; once the dialog is shown, the user's answer holds
//! whatever the page does.

use super::question::{question_answered, question_opens};
use super::{checks, claim, install_supported_now, phone_download, read, InstallClaim, Owner};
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

/// The launch text a restart would lose. Compared with what the offer warned about, it tells
/// whether the user typed since.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum Unsent {
    Nothing,
    Text(String),
    /// What is being typed cannot be read here; true when there is known or assumed to be some.
    Unreadable(bool),
}

impl Unsent {
    pub(crate) fn any(&self) -> bool {
        !matches!(self, Self::Nothing | Self::Unreadable(false))
    }
}

/// Travels with the install job, including when its awaiting task goes away.
#[derive(Default)]
pub(crate) struct EditorLock(Option<Box<dyn FnOnce() + Send>>);

impl EditorLock {
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn acquire(now: Unsent, warned: &Unsent, lock: impl FnOnce() -> Self) -> Option<Self> {
        (&now == warned).then(lock)
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn new(unlock: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(unlock)))
    }

    fn restarting(mut self) {
        self.0 = None;
    }
}

impl Drop for EditorLock {
    fn drop(&mut self) {
        if let Some(unlock) = self.0.take() {
            unlock();
        }
    }
}

/// What a download brought: the version the user accepted, or the name of the one that replaced it.
enum Fetched<P> {
    Offered(P),
    Other(String),
}

/// What the check needs from the app, so tests can drive it without a window or a network.
trait Host: Sync {
    type Package: Send;
    /// Whether the page could be drawing now: a hidden window paints no frame.
    fn in_view(&self) -> impl Future<Output = bool> + Send;
    /// Whether the user's setting and this copy allow a check.
    fn allowed(&self) -> bool;
    fn check(&self) -> impl Future<Output = Result<Option<String>, String>> + Send;
    fn ask(&self, version: &str, message: &str) -> impl Future<Output = bool> + Send;
    /// The text in the native launch editor or the page that a restart would lose.
    fn unsent(&self) -> impl Future<Output = Unsent> + Send;
    fn quitting(&self) -> bool;
    fn busy(&self) -> bool;
    /// Downloads `version` and no other.
    fn download(&self, version: &str) -> impl Future<Output = Result<Fetched<Self::Package>, String>> + Send;
    /// Compare and lock in one main-thread turn. None means the draft changed or could not be checked.
    fn lock_editor(&self, warned: &Unsent) -> impl Future<Output = Option<EditorLock>> + Send;
    fn install(&self, package: Self::Package, editor: EditorLock) -> impl Future<Output = Result<(), String>> + Send;
    /// Says why an install the user asked for did not happen.
    fn tell(&self, message: &str);
}

pub(crate) fn offer(version: &str, unsent: &Unsent) -> String {
    let warning = match unsent {
        Unsent::Nothing => "",
        Unsent::Text(_) => " Your unsent text will be lost if you install it now.",
        Unsent::Unreadable(_) => " Any text you have typed, or type until PandaCode restarts, will be lost if you install it now.",
    };
    format!("PandaCode's window did not finish loading. Version {version} is available.{warning}")
}

async fn watch_page(host: &impl Host, mut ready: watch::Receiver<bool>) {
    let found = tokio::select! {
        biased;
        _ = ready.wait_for(|ready| *ready) => None,
        found = check_without_page(host) => found,
    };
    let Some(mut version) = found else { return };
    let mut warned = host.unsent().await;
    // The page can become ready as the check ends or while the text is read. A statement of its own:
    // the borrow locks the channel, so it must not last while the dialog is open.
    if *ready.borrow() {
        return;
    }
    loop {
        if !host.ask(&version, &offer(&version, &warned)).await {
            return;
        }
        match install_when_idle(host, &version, &warned).await {
            Ok(None) => return,
            // A yes counts only for the version it was given to.
            Ok(Some(other)) => {
                version = other;
                warned = host.unsent().await;
            }
            Err(message) => {
                eprintln!("PandaCode {version} was not installed: {message}");
                host.tell(&message);
                return;
            }
        }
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

/// Installs `version`, or answers the version to offer in its place. `warned` is the text the user
/// knows will go; any other text stops the install.
async fn install_when_idle(host: &impl Host, version: &str, warned: &Unsent) -> Result<Option<String>, String> {
    let unsent = host.unsent().await;
    if !may_install(host)? {
        return Ok(None);
    }
    if unsent.any() && unsent != *warned {
        return Err(TYPED.to_owned());
    }
    let package = match host.download(version).await? {
        Fetched::Offered(package) => package,
        Fetched::Other(newest) => return Ok((!host.quitting()).then_some(newest)),
    };
    // All of it can change during the download; dropping the package releases its claim.
    let editor = host.lock_editor(warned).await;
    if !may_install(host)? {
        return Ok(None);
    }
    host.install(package, editor.ok_or(TYPED)?).await.map(|()| None)
}

/// False when the app is quitting, which needs no explanation. That and the agents are asked last,
/// with no wait between the answer and what follows.
fn may_install(host: &impl Host) -> Result<bool, String> {
    if host.quitting() {
        return Ok(false);
    }
    if host.busy() {
        return Err(BUSY.to_owned());
    }
    Ok(true)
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

    async fn fetch(&self, version: &str) -> Result<Fetched<(tauri_plugin_updater::Update, Vec<u8>)>, String> {
        // The dialog can stay open for hours: ask again for the release it installs.
        let update = self.manifest().await?.ok_or(NOTHING)?;
        if update.version != version {
            return Ok(Fetched::Other(update.version));
        }
        let progress = tokio::sync::Notify::new();
        let transfer = async {
            update.download(|size, _| if size > 0 { progress.notify_one() }, || {}).await.map_err(|e| e.to_string())
        };
        let bytes = phone_download(&progress, transfer).await?;
        Ok(Fetched::Offered((update, bytes)))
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
        !self.quitting() && !updating && self.setting.as_deref().is_some_and(|file| !updates_off(file)) && install_supported_now()
    }

    async fn check(&self) -> Result<Option<String>, String> {
        let current = self.app.package_info().version.to_string();
        let check = async { self.manifest().await.map(|found| found.map(|update| update.version)) };
        match checks().run(&current, check).await {
            Some(outcome) => outcome,
            // A phone's check ended while this one waited: use its answer.
            None => read(|state| state.error.clone().map_or_else(|| Ok(state.pending.clone()), Err)),
        }
    }

    async fn ask(&self, version: &str, message: &str) -> bool {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let (answer, answered) = tokio::sync::oneshot::channel();
        question_opens();
        self.app
            .dialog()
            .message(message)
            .title("PandaCode")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom("Install and restart".into(), "Not now".into()))
            .show(move |install| {
                let _ = answer.send(install);
            });
        let install = answered.await.unwrap_or(false);
        question_answered(version, install);
        install
    }

    /// Only macOS has the native launch editor. No answer from the main thread counts as text.
    #[cfg(target_os = "macos")]
    async fn unsent(&self) -> Unsent {
        use crate::boot_composer::{kept_text, LAUNCH_DRAFT};
        let app = self.app.clone();
        from_main_thread(Unsent::Unreadable(true), |answer| {
            self.app.run_on_main_thread(move || {
                let _ = answer.send(LAUNCH_DRAFT.unsent_text(|key| kept_text(key, || app.get_window("main"))));
            }).is_ok()
        }).await
    }

    /// Elsewhere the boot prompt's text cannot be read without the page: it may hold some, so the
    /// offer warns that it goes, with all that is typed until the restart, and the install still
    /// goes ahead when accepted.
    #[cfg(not(target_os = "macos"))]
    async fn unsent(&self) -> Unsent {
        Unsent::Unreadable(true)
    }

    fn quitting(&self) -> bool {
        quitting(&self.app)
    }

    fn busy(&self) -> bool {
        // A poisoned registry is never taken for idle.
        !crate::run_requests::lock_agents(&self.app.state::<crate::AppState>().agents).is_ok_and(|agents| agents.is_empty())
    }

    async fn download(&self, version: &str) -> Result<Fetched<Self::Package>, String> {
        let guard = claim(Owner::Desktop).ok_or(UPDATING)?;
        match self.fetch(version).await {
            Ok(Fetched::Offered((update, bytes))) => Ok(Fetched::Offered((guard, update, bytes))),
            Ok(Fetched::Other(newest)) => Ok(Fetched::Other(newest)),
            Err(error) => {
                guard.fail(&error);
                Err(error)
            }
        }
    }

    #[cfg(target_os = "macos")]
    async fn lock_editor(&self, warned: &Unsent) -> Option<EditorLock> {
        let app = self.app.clone();
        let warned = warned.clone();
        from_main_thread(None, |answer| {
            self.app.run_on_main_thread(move || {
                if !answer.is_closed() {
                    let _ = answer.send(crate::boot_composer::lock_for_update(app, &warned));
                }
            }).is_ok()
        }).await
    }

    #[cfg(not(target_os = "macos"))]
    async fn lock_editor(&self, _warned: &Unsent) -> Option<EditorLock> {
        Some(EditorLock::default())
    }

    async fn install(&self, (guard, update, bytes): Self::Package, editor: EditorLock) -> Result<(), String> {
        let app = self.app.clone();
        crate::blocking(move || {
            // A quit can begin while this waits for a thread.
            if !quitting(&app) {
                guard.install(app, &update, &bytes)?;
                editor.restarting();
            }
            Ok(())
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

/// Only a missing file defaults to Automatic. A read error can hide a saved Off.
fn updates_off(file: &Path) -> bool {
    match std::fs::read_to_string(file) {
        Ok(mode) => !matches!(mode.as_str(), "automatic" | "notify"),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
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
        /// The text is read for the question; the dialog is not shown yet.
        Unsent,
        Ask,
        Download,
    }

    use std::sync::Arc;
    use tokio::sync::oneshot;

    struct InstallPause {
        started: oneshot::Sender<()>,
        proceed: oneshot::Receiver<Result<(), String>>,
    }

    struct Fake {
        locked: Arc<AtomicBool>,
        locks: AtomicUsize,
        pause: Mutex<Option<InstallPause>>,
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
        /// More is typed from this many `unsent` questions on.
        more_from: usize,
        /// This system cannot read the text.
        unreadable: bool,
        page_draft: Option<crate::boot_composer::LaunchDraft>,
        unsent_asked: AtomicUsize,
        /// The app starts to quit in this step.
        quits_in: Option<Step>,
        quitting: AtomicBool,
        busy_asked: AtomicUsize,
        checks: AtomicUsize,
        prompts: Mutex<Vec<String>>,
        installs: AtomicUsize,
        /// The versions released since the check, one for each download.
        released: Mutex<Vec<String>>,
        installed: Mutex<Vec<String>>,
        told: Mutex<Vec<String>>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                locked: Arc::default(),
                locks: AtomicUsize::default(),
                pause: Mutex::default(),
                page: watch::channel(false).0,
                ready_in: None,
                in_view: AtomicBool::new(true),
                allowed: true,
                found: Ok(Some("2".into())),
                check_takes: Duration::ZERO,
                answer: true,
                busy_from: usize::MAX,
                unsent_from: usize::MAX,
                more_from: usize::MAX,
                unreadable: false,
                page_draft: None,
                unsent_asked: AtomicUsize::new(0),
                quits_in: None,
                quitting: AtomicBool::new(false),
                busy_asked: AtomicUsize::new(0),
                checks: AtomicUsize::new(0),
                prompts: Mutex::default(),
                installs: AtomicUsize::new(0),
                released: Mutex::default(),
                installed: Mutex::default(),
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
        type Package = String;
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
        async fn ask(&self, _version: &str, message: &str) -> bool {
            self.prompts.lock().unwrap().push(message.into());
            self.step(Step::Ask).await;
            self.answer
        }
        async fn unsent(&self) -> Unsent {
            let asked = self.unsent_asked.fetch_add(1, Ordering::SeqCst);
            self.step(Step::Unsent).await;
            if let Some(draft) = &self.page_draft {
                if asked == self.unsent_from {
                    draft.report(7, "current", 2, true);
                }
                return draft.unsent_text(|_| panic!("the page owns the field"));
            }
            match (self.unreadable, asked >= self.unsent_from, asked >= self.more_from) {
                (true, ..) => Unsent::Unreadable(true),
                (_, _, true) => Unsent::Text("typed more".into()),
                (_, true, _) => Unsent::Text("typed".into()),
                _ => Unsent::Nothing,
            }
        }
        fn quitting(&self) -> bool {
            self.quitting.load(Ordering::SeqCst)
        }
        fn busy(&self) -> bool {
            self.busy_asked.fetch_add(1, Ordering::SeqCst) >= self.busy_from
        }
        async fn download(&self, version: &str) -> Result<Fetched<String>, String> {
            assert!(!self.locked.load(Ordering::SeqCst));
            self.step(Step::Download).await;
            let newest = self.released.lock().unwrap().pop().unwrap_or_else(|| version.into());
            Ok(if newest == version { Fetched::Offered(newest) } else { Fetched::Other(newest) })
        }
        async fn lock_editor(&self, warned: &Unsent) -> Option<EditorLock> {
            EditorLock::acquire(self.unsent().await, warned, || {
                if self.page_draft.is_some() || self.unreadable {
                    return EditorLock::default();
                }
                self.locks.fetch_add(1, Ordering::SeqCst);
                let locked = self.locked.clone();
                assert!(!locked.swap(true, Ordering::SeqCst));
                EditorLock::new(move || locked.store(false, Ordering::SeqCst))
            })
        }
        async fn install(&self, version: String, editor: EditorLock) -> Result<(), String> {
            let pause = self.pause.lock().unwrap().take();
            if let Some(pause) = pause {
                pause.started.send(()).unwrap();
                pause.proceed.await.unwrap()?;
            }
            self.installed.lock().unwrap().push(version);
            self.installs.fetch_add(1, Ordering::SeqCst);
            editor.restarting();
            Ok(())
        }
        fn tell(&self, message: &str) {
            self.told.lock().unwrap().push(message.into());
        }
    }

    #[tokio::test]
    async fn the_final_read_blocks_edits_through_restart_and_unlocks_on_failure() {
        for exit in ["restart", "failure", "cancel", "panic"] {
            let (started, installing) = oneshot::channel();
            let (finish, proceed) = oneshot::channel();
            let fake = Arc::new(Fake {
                pause: Mutex::new(Some(InstallPause { started, proceed })),
                ..Fake::default()
            });
            let host = fake.clone();
            let task = tokio::spawn(async move { install_when_idle(&*host, "2", &Unsent::Nothing).await });
            installing.await.unwrap();
            assert!(fake.locked.load(Ordering::SeqCst), "an edit would be accepted during {exit}");
            match exit {
                "cancel" => task.abort(),
                "panic" => drop(finish),
                "failure" => finish.send(Err("replacement failed".into())).unwrap(),
                _ => finish.send(Ok(())).unwrap(),
            }
            let result = task.await;
            match exit {
                "cancel" => assert!(result.unwrap_err().is_cancelled()),
                "panic" => assert!(result.unwrap_err().is_panic()),
                "failure" => assert_eq!(result.unwrap(), Err("replacement failed".into())),
                _ => assert_eq!(*fake.installed.lock().unwrap(), ["2"]),
            }
            assert_eq!(fake.locked.load(Ordering::SeqCst), exit == "restart");
        }
    }

    #[tokio::test]
    async fn a_changed_draft_never_locks_and_a_late_refusal_unlocks() {
        for fake in [
            Fake { unsent_from: 1, ..Fake::default() },
            Fake { busy_from: 1, ..Fake::default() },
            Fake { quits_in: Some(Step::Download), ..Fake::default() },
        ] {
            let result = install_when_idle(&fake, "2", &Unsent::Nothing).await;
            if fake.unsent_from == 1 {
                assert_eq!(result, Err(TYPED.into()));
                assert_eq!(fake.locks.load(Ordering::SeqCst), 0);
            } else {
                assert_eq!(result, if fake.quitting() { Ok(None) } else { Err(BUSY.into()) });
                assert_eq!(fake.locks.load(Ordering::SeqCst), 1);
            }
            assert!(!fake.locked.load(Ordering::SeqCst));
            assert_eq!(fake.counts().2, 0);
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
        for (step, checks) in [(Step::Wait, 0), (Step::Check, 1), (Step::Checked, 1), (Step::Unsent, 1)] {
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
    fn only_a_missing_setting_uses_the_default() {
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
        std::fs::write(&file, "of").unwrap();
        let damaged = updates_off(&file);
        std::fs::write(&file, [0xff]).unwrap();
        let invalid_utf8 = updates_off(&file);
        let unreadable = updates_off(&dir);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(damaged && invalid_utf8 && unreadable);
    }

    /// Native owns the installing phase: the page can go away and never end it.
    #[test]
    fn a_setting_changed_during_an_install_is_saved_and_nothing_else() {
        let _tests = crate::app_updates::test_lock();
        let dir = std::env::temp_dir().join(format!("pandacode-update-mode-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(SETTING_FILE);
        let publish = |pending: &str, phase: &str, mode: &str| {
            crate::app_updates::app_update_publish("1".into(), Some(pending.into()), None, Some(phase.into()), Some(mode.into()));
        };
        *SETTING.lock().unwrap() = Some(file.clone());
        publish("2", "ready", "automatic");
        publish("3", "installing", "off");
        *SETTING.lock().unwrap() = None;
        *SAVED.lock().unwrap() = None;
        assert!(updates_off(&file));
        assert!(read(|state| !state.desktop_busy && state.pending.as_deref() == Some("2")));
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
    async fn an_empty_page_field_still_needs_the_warning_until_restart() {
        for unsent_from in [usize::MAX, 1, 2] {
            let draft = crate::boot_composer::LaunchDraft::default();
            draft.install(7);
            draft.commit(7, "current", 1, false);
            let fake = never_ready(Fake { page_draft: Some(draft), unsent_from, ..Fake::default() }).await;
            assert!(fake.prompts.lock().unwrap()[0].contains("type until PandaCode restarts, will be lost"));
            assert_eq!(fake.locks.load(Ordering::SeqCst), 0);
            assert_eq!(fake.counts(), (1, 1, usize::from(unsent_from == usize::MAX)));
            if unsent_from != usize::MAX {
                assert_eq!(*fake.told.lock().unwrap(), [TYPED]);
            }
        }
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
    async fn text_typed_after_the_warning_stops_the_install() {
        // While the dialog was open, or during the download.
        for more_from in [1, 2] {
            let fake = never_ready(Fake { unsent_from: 0, more_from, ..Fake::default() }).await;
            assert!(fake.prompts.lock().unwrap()[0].contains("unsent text will be lost"));
            assert_eq!(fake.counts(), (1, 1, 0), "{more_from}");
            assert_eq!(*fake.told.lock().unwrap(), [TYPED], "{more_from}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn where_text_cannot_be_read_the_offer_says_all_typed_text_goes_and_the_install_works() {
        let fake = never_ready(Fake { unreadable: true, ..Fake::default() }).await;
        assert!(fake.prompts.lock().unwrap()[0].ends_with("or type until PandaCode restarts, will be lost if you install it now."), "{:?}", fake.prompts);
        assert_eq!(fake.counts(), (1, 1, 1));
        assert!(fake.told.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_yes_installs_only_the_version_it_was_given_to() {
        let newer = || Fake { released: Mutex::new(vec!["3".into()]), ..Fake::default() };
        let fake = never_ready(newer()).await;
        let prompts = fake.prompts.lock().unwrap().clone();
        assert!(prompts.len() == 2 && prompts[0].contains("Version 2 ") && prompts[1].contains("Version 3 "), "{prompts:?}");
        assert_eq!(*fake.installed.lock().unwrap(), ["3"]);
        // The new question warns about the text there is by then.
        let fake = never_ready(Fake { unsent_from: 2, ..newer() }).await;
        assert!(fake.prompts.lock().unwrap()[1].contains("unsent text will be lost"));
        assert_eq!(fake.counts(), (1, 2, 1));
        // An app that quits meanwhile asks nothing more.
        assert_eq!(never_ready(Fake { quits_in: Some(Step::Download), ..newer() }).await.counts(), (1, 1, 0));
        // The desktop compares the manifest it downloads from with the accepted version.
        let source = include_str!("page_fallback.rs");
        let fetch = &source[source.find("async fn fetch(").unwrap()..];
        let fetch = &fetch[..fetch.find("\n    }\n").unwrap()];
        assert!(fetch.find("if update.version != version").unwrap() < fetch.find("update.download(").unwrap());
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
        assert!(body("#[cfg(target_os = \"macos\")]\n    async fn unsent(").contains("from_main_thread(Unsent::Unreadable(true),"), "nor does its text count as sent");
    }

    /// The page can become ready while the question is open: its updater must not restart under it.
    #[test]
    fn the_page_installs_nothing_while_the_question_is_open() {
        let source = include_str!("page_fallback.rs");
        let ask = &source[source.find("async fn ask(&self, version: &str, message: &str) -> bool {\n        use").unwrap()..];
        let ask = &ask[..ask.find("\n    }\n").unwrap()];
        let at = |text: &str| ask.find(text).unwrap_or_else(|| panic!("{text}"));
        assert!(at("question_opens()") < at(".show(") && at("answered.await") < at("question_answered(version, install)"));
        let install = include_str!("../app_updates.rs").split_once("pub async fn app_update_install(").unwrap().1;
        assert!(install.find("question::held_back(").unwrap() < install.find("claim_download(").unwrap());
    }

    /// Off macOS the text cannot be read, so it counts as unsent: the offer warns
    /// (`where_text_cannot_be_read_the_offer_says_all_typed_text_goes_and_the_install_works`).
    #[test]
    fn text_that_cannot_be_read_counts_as_unsent() {
        let source = include_str!("page_fallback.rs");
        let desktop = &source[source.find("impl Host for Desktop").unwrap()..];
        let other = &desktop[desktop.find("#[cfg(not(target_os = \"macos\"))]\n    async fn unsent(").unwrap()..];
        assert!(other[..other.find("\n    }\n").unwrap()].ends_with("{\n        Unsent::Unreadable(true)"), "{other}");
    }
}
