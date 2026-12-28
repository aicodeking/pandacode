//! PandaCode's own updates.
//!
//! The webview schedules updates and Rust owns installs for both desktop and phone. The page
//! (`src/app-updates.ts`): it checks GitHub Releases at launch and every six hours, downloads a
//! newer version in the background and requests an install once nothing is running. Rust
//! owns the half a paired phone needs (docs/remote-access.md, "Updates"): whether an update is
//! waiting, whether this copy can install over itself, a restart in flight, and the last check's
//! failure. `host.updateStatus`, `host.checkUpdate` and `host.updateAndRestart`
//! (`remote/methods/host_methods.rs`) read and write the same state as the page — so a phone sees a
//! check the desktop already made without a second request to GitHub, and the page's own automatic
//! check keeps working unchanged. Whichever side checked last wins; that is deliberate.
//! A page that never starts cannot check at all: `page_fallback` then checks once from Rust.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use tauri::Manager;

pub(crate) mod page_fallback;
mod question;
pub(crate) mod targets;

/// Longest version or error text kept: a phone shows it, and its page has a budget.
const MAX_VERSION: usize = 64;
const MAX_ERROR: usize = 300;

/// Limit gaps between chunks, never the total time for a large signed update.
const DOWNLOAD_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

pub(crate) async fn phone_download<T>(
    progress: &tokio::sync::Notify,
    transfer: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::pin!(transfer);
    loop {
        tokio::select! {
            biased;
            result = &mut transfer => return result,
            _ = progress.notified() => continue,
            _ = tokio::time::sleep(DOWNLOAD_IDLE) => return Err("Update download stalled.".into()),
        }
    }
}

/// What is known about this computer's update, shared by the webview's updater and the remote
/// `host.*` methods.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct HostUpdateState {
    /// The running version, once a publisher said; empty until then.
    pub(crate) current: String,
    /// The version an update would install, when one was found.
    pub(crate) pending: Option<String>,
    /// An install-and-restart is under way.
    install: Option<u64>,
    /// The desktop's own updater is downloading or installing an update, as the page last said:
    /// a phone must not start a second install over it.
    pub(crate) desktop_busy: bool,
    /// The last check's failure, a short sentence.
    pub(crate) error: Option<String>,
    /// Whether the webview (or a remote check) has published anything yet. Until it has, the status
    /// answers the running version and how this copy was installed instead of blank values.
    pub(crate) published: bool,
}

/// Set under the agents lock once an install commits to replacing files.
/// No agent, speech helper or profiler may start until the claim is released.
/// Windows cannot overwrite a running executable.
static ENGINES_HELD: AtomicBool = AtomicBool::new(false);
/// Set from quitting on and never cleared: a late update status or failed install, which lift
/// `ENGINES_HELD`, must not let a helper start that would outlive the app.
static ENGINES_SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

/// Messages on their way to the computer that runs their thread. They own no agent here.
static MIRROR_SENDS: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct MirrorSend(());

/// Call with the agents lock held, which `begin_install` holds too. `None` while an install runs.
pub(crate) fn mirror_send() -> Option<MirrorSend> {
    if installing() { return None; }
    MIRROR_SENDS.fetch_add(1, Ordering::SeqCst);
    Some(MirrorSend(()))
}

impl Drop for MirrorSend {
    fn drop(&mut self) { MIRROR_SENDS.fetch_sub(1, Ordering::SeqCst); }
}

static INSTALL_ENDED: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub(crate) fn installing() -> bool {
    #[cfg(test)]
    if !tests::HOLDS_ENGINES.get() { return false; }
    ENGINES_HELD.load(Ordering::SeqCst)
}

pub(crate) async fn wait_for_install() {
    loop {
        let ended = INSTALL_ENDED.notified();
        if !installing() { return; }
        ended.await;
    }
}

pub(crate) fn engines_held() -> bool {
    let held = ENGINES_SHUTTING_DOWN.load(Ordering::SeqCst) || ENGINES_HELD.load(Ordering::SeqCst);
    // Tests share this process: a test's hold must not refuse the helpers of tests beside it.
    #[cfg(test)]
    let held = held && tests::HOLDS_ENGINES.get();
    held
}

/// On exit: keep the hold even if a helper cannot be stopped.
pub(crate) fn hold_engines_for_shutdown(app: &tauri::AppHandle) {
    ENGINES_SHUTTING_DOWN.store(true, Ordering::SeqCst);
    if let Err(error) = stop_engines(app) {
        eprintln!("{error}");
    }
}

fn stop_engines(app: &tauri::AppHandle) -> Result<(), String> {
    let speech = app.try_state::<crate::voice::Voice>().is_none_or(|voice| voice.stop_engine());
    let profiler = crate::panda_router::stop_profilers();
    match (speech, profiler) {
        (true, true) => Ok(()),
        (false, _) => Err("Could not stop the speech helper. Try again.".into()),
        (_, false) => Err("Could not stop the task profiler. Try again.".into()),
    }
}

/// A failed kill may race a normal exit. Only a confirmed exit frees the registration.
pub(crate) fn stop_child(
    child: &mut std::process::Child,
    kill: impl FnOnce(&mut std::process::Child) -> std::io::Result<()>,
) -> bool {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    let killed = kill(child);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if killed.is_ok() && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => return false,
        }
    }
}

/// Lifts an install's hold, never the one for shutdown.
fn release_engines() {
    if ENGINES_HELD.swap(false, Ordering::SeqCst) {
        // notify_one retains a wake even if a skipped tick has yet to start waiting.
        crate::schedules::notify_changed();
        crate::bots::schedule::notify();
    }
    INSTALL_ENDED.notify_waiters();
}

fn state() -> &'static Mutex<HostUpdateState> {
    static STATE: OnceLock<Mutex<HostUpdateState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(HostUpdateState::default()))
}

fn locked() -> MutexGuard<'static, HostUpdateState> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads the shared state under the lock.
pub(crate) fn read<R>(f: impl FnOnce(&HostUpdateState) -> R) -> R {
    f(&locked())
}

/// Changes the shared state under the lock.
pub(crate) fn update<R>(f: impl FnOnce(&mut HostUpdateState) -> R) -> R {
    f(&mut locked())
}

impl HostUpdateState {
    pub(crate) fn restarting(&self) -> bool {
        self.install.is_some()
    }


    /// The wire shape `host.updateStatus` and `host.checkUpdate` answer, with `fallback_version`
    /// (this build's own) standing in for a state nothing published. `installable` is how this
    /// copy was installed ([`install_supported`]): Rust's answer alone, never a publisher's.
    pub(crate) fn to_json(&self, fallback_version: &str, installable: bool) -> Value {
        json!({
            "currentVersion": if self.current.is_empty() { fallback_version } else { &self.current },
            "update": self.pending.as_ref().map(|version| json!({"version": version})),
            "installable": installable,
            "restarting": self.restarting(),
            "error": self.error,
        })
    }
}

fn bounded(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Records one check's outcome: a version found, nothing new, or why it failed. A failure clears
/// the pending version (it may no longer be there) and never leaves a restart promised.
fn apply_check(state: &mut HostUpdateState, current: &str, outcome: Result<Option<String>, String>) {
    if state.restarting() { return; }
    state.published = true;
    if !current.is_empty() {
        state.current = bounded(current, MAX_VERSION);
    }
    match outcome {
        Ok(pending) => {
            state.pending = pending.map(|version| bounded(&version, MAX_VERSION));
            state.error = None;
        }
        Err(error) => {
            state.pending = None;
            state.error = Some(bounded(&error, MAX_ERROR));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Owner {
    Desktop,
    Phone,
}

/// The guard belongs to the native job, never the page. Dropping a failed or
/// cancelled job frees only its own slot. A successful restart keeps it until exit.
pub(crate) struct InstallClaim {
    id: Option<u64>,
    owner: Owner,
}

pub(crate) fn claim(owner: Owner) -> Option<InstallClaim> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    update(|state| {
        if state.restarting() || (owner == Owner::Phone && state.desktop_busy) {
            return None;
        }
        state.published = true;
        state.install = Some(NEXT.fetch_add(1, Ordering::Relaxed));
        state.error = None;
        Some(InstallClaim { id: state.install, owner })
    })
}

#[derive(Debug)]
enum AdmissionError {
    Busy(&'static str),
    Failed(String),
}

impl AdmissionError {
    fn message(self) -> String {
        match self {
            Self::Busy(reason) => reason.into(),
            Self::Failed(error) => error,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum InstallOutcome {
    Installing,
    Busy { reason: &'static str },
    Held,
}

impl InstallClaim {
    fn begin_install(&self, state: &crate::AppState, version: &str) -> Result<(), AdmissionError> {
        use AdmissionError::{Busy, Failed};
        // Admission takes agents first too. Team reservations cover the gap between
        // reserving a worker or lead and registering its agent.
        let agents = crate::run_requests::lock_agents(&state.agents).map_err(|_| Failed("Agent state is unavailable.".into()))?;
        if state.shutdown.load(Ordering::SeqCst) != 0 {
            return Err(Failed(crate::SHUTDOWN_ERROR.into()));
        }
        // Keep the agents lock from this check through hold(), just as
        // agent_updates::reserve_install does through its own claim.
        if crate::agent_updates::ensure_not_installing().is_err() {
            return Err(Busy(crate::agent_updates::INSTALL_ERROR));
        }
        let launching = || {
            let store = state.store.lock().map_err(|e| e.to_string())?;
            crate::architect::has_launch_reservation(&store)
        };
        if !agents.is_empty() || launching().map_err(Failed)? {
            return Err(Busy("Agents are still running. Try the update again when they finish."));
        }
        if MIRROR_SENDS.load(Ordering::SeqCst) > 0 {
            return Err(Busy("A message is still being sent to another computer. Try the update again in a moment."));
        }
        // A console owns an agent lease until it enters the live registry.
        if crate::terminal::any_live_harness().map_err(Failed)? {
            return Err(Busy("Close the open agent console to finish the update."));
        }
        self.hold(version);
        // Windows can exit inside the installer, bypassing quit's cleanup wait. A tick
        // enters before checking the hold, so it either skips or prevents this install.
        if !crate::schedules::claim_cleanup().idle() {
            release_engines();
            return Err(Busy("Scheduled work is starting. Try the update again when it finishes."));
        }
        Ok(())
    }

    fn hold(&self, version: &str) {
        update(|state| {
            assert!(self.id.is_some() && self.id == state.install);
            state.pending = Some(bounded(version, MAX_VERSION));
            ENGINES_HELD.store(true, Ordering::SeqCst);
        });
    }

    fn finish(&mut self, record: impl FnOnce(&mut HostUpdateState)) {
        let Some(id) = self.id.take() else { return };
        update(|state| {
            if state.install == Some(id) {
                state.install = None;
                release_engines();
                record(state);
            }
        });
    }

    pub(crate) fn fail(mut self, error: &str) {
        self.finish(|state| state.error = Some(bounded(error, MAX_ERROR)));
    }

    pub(crate) fn withdrawn(mut self) {
        self.finish(|state| {
            state.pending = None;
            state.error = None;
        });
    }

    /// Run on the blocking pool, with the guard inside the job so losing the
    /// requesting webview cannot lift the hold while files are being replaced.
    pub(crate) fn install(self, app: tauri::AppHandle, update: &tauri_plugin_updater::Update, bytes: &[u8]) -> Result<(), String> {
        if let Err(error) = self.begin_install(&app.state::<crate::AppState>(), &update.version) {
            let error = error.message();
            self.fail(&error);
            return Err(error);
        }
        self.install_held(app, update, bytes)
    }

    fn install_held(mut self, app: tauri::AppHandle, update: &tauri_plugin_updater::Update, bytes: &[u8]) -> Result<(), String> {
        let _ = crate::local_signing::sign_running_app();
        self.replace_held(|| stop_engines(&app), || update.install(bytes).map_err(|e| e.to_string()))?;
        let _ = crate::local_signing::sign_running_app();
        match self.owner {
            Owner::Desktop => crate::app_restart::restart_app(app),
            Owner::Phone => app.restart(),
        }
        self.id = None;
        Ok(())
    }

    #[cfg(test)]
    fn replace(
        &mut self,
        version: &str,
        stop: impl FnOnce() -> Result<(), String>,
        install: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        self.hold(version);
        self.replace_held(stop, install)
    }

    fn replace_held(
        &mut self,
        stop: impl FnOnce() -> Result<(), String>,
        install: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if let Err(message) = stop().and_then(|()| install()) {
            self.finish(|state| state.error = Some(bounded(&message, MAX_ERROR)));
            return Err(message);
        }
        Ok(())
    }
}

impl Drop for InstallClaim {
    fn drop(&mut self) {
        self.finish(|_| {});
    }
}

/// Keep the verified bytes paired with their original updater resource. The
/// plugin's JS download stores private bytes that only its JS install can use.
struct Download {
    update: Arc<tauri_plugin_updater::Update>,
    bytes: Vec<u8>,
}
impl tauri::Resource for Download {}

#[tauri::command]
pub async fn app_update_download(webview: tauri::Webview, rid: u32, replaces: Option<u32>, progress: tauri::ipc::Channel<u8>) -> Result<u32, String> {
    let newer = download(&webview, rid, |percent| { let _ = progress.send(percent); }).await?;
    // Only a complete newer version replaces the ready one: a failure leaves that installable. Both
    // are in memory until here, which is fine for that short time. The old one may be gone already.
    if let Some(old) = replaces { let _ = webview.resources_table().take::<Download>(old); }
    Ok(newer)
}

async fn download<R: tauri::Runtime>(webview: &tauri::Webview<R>, rid: u32, progress: impl FnMut(u8)) -> Result<u32, String> {
    let update = webview.resources_table().get::<tauri_plugin_updater::Update>(rid).map_err(|e| e.to_string())?;
    let bytes = page_download(progress, async |mut on_chunk| {
        update.download(|size, total| on_chunk.report(size, total), || {}).await.map_err(|e| e.to_string())
    }).await?;
    Ok(webview.resources_table().add(Download { update, bytes }))
}

async fn page_download<F: FnMut(u8)>(
    progress: F,
    transfer: impl AsyncFnOnce(PageProgress<F>) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    let activity = Arc::new(tokio::sync::Notify::new());
    let on_chunk = PageProgress { activity: activity.clone(), received: 0, last: None, progress };
    phone_download(&activity, transfer(on_chunk)).await
}

struct PageProgress<F> {
    activity: Arc<tokio::sync::Notify>,
    received: u64,
    last: Option<u8>,
    progress: F,
}

impl<F: FnMut(u8)> PageProgress<F> {
    fn report(&mut self, chunk: usize, total: Option<u64>) {
        // Bytes can arrive without a known total or a change in the displayed percentage.
        if chunk > 0 { self.activity.notify_one(); }
        self.received += chunk as u64;
        if let Some(total) = total.filter(|n| *n > 0) {
            let percent = ((self.received * 100 + total / 2) / total).min(100) as u8;
            if self.last != Some(percent) {
                self.last = Some(percent);
                (self.progress)(percent);
            }
        }
    }
}

fn claim_download<R: tauri::Runtime>(
    webview: &tauri::Webview<R>, rid: u32, state: &crate::AppState, version: &str,
) -> Result<(InstallClaim, Arc<Download>), AdmissionError> {
    claim_resource(state, version, || webview.resources_table().take::<Download>(rid).map_err(|e| e.to_string()))
}

fn claim_resource<T>(
    state: &crate::AppState, version: &str, take: impl FnOnce() -> Result<T, String>,
) -> Result<(InstallClaim, T), AdmissionError> {
    use AdmissionError::{Busy, Failed};
    let guard = claim(Owner::Desktop).ok_or(Busy("Another update is already in progress."))?;
    // Only a permanent failure consumes the resource before installation.
    match guard.begin_install(state, version) {
        Ok(()) => Ok((guard, take().map_err(Failed)?)),
        Err(Failed(error)) => {
            drop(take().map_err(Failed)?);
            guard.fail(&error);
            Err(Failed(error))
        }
        Err(busy) => Err(busy),
    }
}

/// `automatic` is false when the user asked the page for this install.
#[tauri::command]
pub async fn app_update_install(webview: tauri::Webview, rid: u32, automatic: bool) -> Result<InstallOutcome, String> {
    if !install_supported_now() {
        return Err("This copy of PandaCode cannot update itself. Install the latest version manually.".into());
    }
    crate::blocking(move || {
        let version = webview.resources_table().get::<Download>(rid).map_err(|e| e.to_string())?.update.version.clone();
        if let Some(outcome) = question::held_back(&version, automatic) { return Ok(outcome); }
        let app = webview.app_handle().clone();
        let (guard, download) = match claim_download(&webview, rid, &app.state::<crate::AppState>(), &version) {
            Ok(ready) => ready,
            Err(AdmissionError::Busy(reason)) => return Ok(InstallOutcome::Busy { reason }),
            Err(AdmissionError::Failed(error)) => return Err(error),
        };
        guard.install_held(app, &download.update, &download.bytes)?;
        Ok(InstallOutcome::Installing)
    }).await
}

/// The wire shape a phone reads, seeding this build's version when nothing has been published yet,
/// so a fresh host answers sensibly rather than blank.
pub(crate) fn status_json(version: &str) -> Value {
    read(|state| state.to_json(version, install_supported_now()))
}

/// Whether this copy may install over itself: decided here from how it was installed, never from
/// what a page published.
pub(crate) fn installable_now() -> bool {
    install_supported_now()
}

/// Whether the updater may install over this copy. On Linux it replaces `$APPIMAGE`, or
/// else the running executable: an unpacked AppImage or a distro package would get a whole
/// AppImage written over its program, so those copies only report updates.
#[tauri::command]
pub fn app_update_install_supported() -> bool {
    install_supported_now()
}

fn install_supported_now() -> bool {
    targets::install_supported(
        std::env::consts::OS,
        tauri::utils::platform::current_exe().ok().as_deref(),
        std::env::var_os("APPIMAGE").as_deref(),
        std::env::var_os("APPDIR").as_deref(),
        &std::env::temp_dir(),
    )
}

/// What the webview's updater knows, from `src/app-updates.ts`: called after every state change so
/// a phone's `host.updateStatus` shows a check the desktop already made. `current` is empty until
/// the page has read its own version; the status then answers this build's. `phase` is the
/// updater's state kind: `downloading` holds off a phone's install. Whether this
/// copy can install is never taken from the page (an `installable` argument is ignored), and the
/// command is desktop-only: a browser tab cannot reach it (`web_server::web_blocked_command`).
/// `installing` brings only the setting. `mode` is the user's update setting, kept for a launch whose page never starts (`page_fallback`).
#[tauri::command]
pub fn app_update_publish(current: String, pending: Option<String>, error: Option<String>, phase: Option<String>, mode: Option<String>) {
    if let Some(mode) = mode {
        page_fallback::remember_setting(&mode);
    }
    // The install's own claim says who installs: a page that goes away could never end this phase.
    if phase.as_deref() == Some("installing") {
        return;
    }
    publish(current, pending, error, phase);
}

fn publish(current: String, pending: Option<String>, error: Option<String>, phase: Option<String>) {
    update(|state| {
        state.desktop_busy = desktop_busy(phase.as_deref());
        if state.restarting() {
            return;
        }
        state.published = true;
        if !current.trim().is_empty() {
            state.current = bounded(current.trim(), MAX_VERSION);
        }
        state.pending = pending.filter(|version| !version.trim().is_empty()).map(|version| bounded(version.trim(), MAX_VERSION));
        state.error = error.filter(|message| !message.trim().is_empty()).map(|message| bounded(message.trim(), MAX_ERROR));
    });
}

/// Whether the page's updater phase owns the install: a download or an install in progress.
fn desktop_busy(phase: Option<&str>) -> bool {
    matches!(phase, Some("downloading" | "installing"))
}

/// One updater check at a time. A caller that arrives while another check runs waits for it and
/// shares its answer instead of asking GitHub again.
#[derive(Default)]
pub(crate) struct CheckGate {
    running: tokio::sync::Mutex<()>,
    finished: AtomicU64,
}

impl CheckGate {
    /// Runs `check` unless another caller finished one while this caller waited, in which case it
    /// answers `None` and the state already holds the shared answer.
    pub(crate) async fn run(
        &self,
        current: &str,
        check: impl std::future::Future<Output = Result<Option<String>, String>>,
    ) -> Option<Result<Option<String>, String>> {
        let seen = self.finished.load(Ordering::SeqCst);
        let _turn = self.running.lock().await;
        if self.finished.load(Ordering::SeqCst) != seen {
            return None;
        }
        let outcome = check.await;
        update(|state| apply_check(state, current, outcome.clone()));
        self.finished.fetch_add(1, Ordering::SeqCst);
        Some(outcome)
    }
}

/// The one gate every check passes through, so two phones never make two requests at once.
pub(crate) fn checks() -> &'static CheckGate {
    static CHECKS: OnceLock<CheckGate> = OnceLock::new();
    CHECKS.get_or_init(CheckGate::default)
}

/// The shared state is process-global, so tests that read or write it take turns here and reset it
/// first, whatever module they live in.
#[cfg(test)]
pub(crate) fn test_lock() -> MutexGuard<'static, ()> {
    static TESTS: Mutex<()> = Mutex::new(());
    let guard = TESTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *locked() = HostUpdateState::default();
    guard
}

#[cfg(test)]
pub(crate) fn test_install(state: &crate::AppState) -> Result<impl Sized, String> {
    let lock = tests::EngineHold::new();
    Ok((test_begin_install(state)?, lock))
}

/// Serialize the shared claim barrier with installs while driving a tick in a test.
#[cfg(test)]
pub(crate) fn test_install_lock() -> impl Sized {
    tests::EngineHold::new()
}

/// Caller already owns the update test lock while driving an in-flight claim.
#[cfg(test)]
pub(crate) fn test_begin_install(state: &crate::AppState) -> Result<InstallClaim, String> {
    let guard = claim(Owner::Desktop).unwrap();
    if let Err(error) = guard.begin_install(state, "2") {
        assert!(!installing(), "refusal must release the hold before the guard drops");
        return Err(error.message());
    }
    Ok(guard)
}

#[cfg(test)]
#[allow(unexpected_cfgs)] // updater_loopback requires Tauri's optional mock runtime.
mod tests {
    #[cfg(all(target_os = "macos", updater_loopback))]
    mod loopback;
    mod refused;

    use super::*;
    use crate::panda_router::{ErrorKind, Router, ONNX_AVAILABLE};
    use pandacode_engine_protocol::speech::Failure;

    thread_local! {
        /// Whether this thread's test owns the hold (see `engines_held`).
        pub(super) static HOLDS_ENGINES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Opt into the process-wide hold for one test, serializing with other update tests.
    pub(super) struct EngineHold(#[allow(dead_code)] MutexGuard<'static, ()>);

    impl EngineHold {
        pub(super) fn new() -> Self {
            let hold = Self(test_lock());
            HOLDS_ENGINES.set(true);
            hold
        }
    }

    impl Drop for EngineHold {
        fn drop(&mut self) {
            release_engines();
            ENGINES_SHUTTING_DOWN.store(false, Ordering::SeqCst);
            HOLDS_ENGINES.set(false);
        }
    }

    #[test]
    fn update_hold_blocks_helpers_until_install_fails() {
        // Without model files a helper that starts answers with its own error.
        let dir = std::env::temp_dir().join(format!("pandacode-engine-hold-{}", uuid::Uuid::new_v4()));
        let speech = || crate::voice::Voice::start_speech_helper(&dir.join("missing.gguf")).unwrap_err();
        let profiler = || Router::load(&dir).err().unwrap();
        let _hold = EngineHold::new();
        let publish = |phase: &str| super::publish(String::new(), None, None, Some(phase.into()));

        let guard = claim(Owner::Desktop).unwrap();
        guard.hold("2");
        publish("installing");
        assert!(engines_held());
        assert_eq!(speech(), Failure::Died);
        if ONNX_AVAILABLE {
            let error = profiler();
            assert_eq!(error.kind, ErrorKind::EngineFailure);
            assert!(error.message.contains("installing an update"), "{error}");
        }

        guard.fail("failed");
        publish("error");
        assert!(!engines_held());
        assert!(matches!(speech(), Failure::Engine(_)), "the speech helper runs again");
        if ONNX_AVAILABLE {
            assert_eq!(profiler().kind, ErrorKind::CorruptAsset, "the profiler runs again and misses its files");
        }
    }

    #[test]
    fn late_update_publish_and_failed_install_cannot_release_shutdown_hold() {
        let dir = std::env::temp_dir().join(format!("pandacode-shutdown-hold-{}", uuid::Uuid::new_v4()));
        let refused = |after: &str| {
            assert!(engines_held(), "{after}");
            assert_eq!(crate::voice::Voice::start_speech_helper(&dir.join("missing.gguf")).unwrap_err(), Failure::Died, "{after}");
            if ONNX_AVAILABLE {
                // A profiler that started would report its missing files as corrupt.
                assert_eq!(Router::load(&dir).err().unwrap().kind, ErrorKind::EngineFailure, "{after}");
            }
        };
        let _hold = EngineHold::new();
        ENGINES_SHUTTING_DOWN.store(true, Ordering::SeqCst);
        for phase in ["downloading", "ready", "current", "error"] {
            let guard = claim(Owner::Desktop).unwrap();
            guard.hold("2");
            publish(String::new(), None, None, Some(phase.into()));
            drop(guard);
            assert!(!ENGINES_HELD.load(Ordering::SeqCst), "{phase}");
            refused(phase);
        }
        let guard = claim(Owner::Desktop).unwrap();
        guard.hold("2");
        guard.fail("failed");
        refused("failed install");
    }

    #[test]
    fn install_refuses_a_taken_message_until_failure_then_admits_it_once() {
        use crate::message_queue::{add, list, restore, take};
        let _test = EngineHold::new();
        let (state, project) = crate::concurrent_task_tests::test_state();
        let (sid, entry) = {
            let store = state.store.lock().unwrap();
            let sid = store.create_session(&project, "codex", "default", "ask").unwrap().id;
            let entry = add(&store, &sid, "queued", &json!([])).unwrap();
            (sid, take(&store, &entry.id).unwrap())
        };
        let send = || {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            crate::prepare_task_run(&state, sid.clone(), Some(entry.text.clone()), vec![], tx, Default::default())
        };
        let guard = claim(Owner::Phone).unwrap();
        // A phone owns the download, but it has not decided to install yet.
        crate::check_run_available(&state, &crate::run_requests::lock_agents(&state.agents).unwrap(), &sid).unwrap();
        guard.begin_install(&state, "2").unwrap();
        assert_eq!(send().err().as_deref(), Some(crate::APP_INSTALL_ERROR));
        restore(&state.store.lock().unwrap(), &entry).unwrap();
        guard.fail("disk full");
        {
            let store = state.store.lock().unwrap();
            assert_eq!(list(&store, Some(&sid)).unwrap().len(), 1);
            take(&store, &entry.id).unwrap();
            assert!(take(&store, &entry.id).is_err());
        }
        send().unwrap();
        assert_eq!(send().err().as_deref(), Some(crate::ALREADY_RUNNING_ERROR));
    }

    #[test]
    fn live_console_defers_install_until_reaped() {
        let _test = EngineHold::new();
        let (state, _) = crate::concurrent_task_tests::test_state();
        let live = crate::terminal::register_test_harness("update-console", "ask", &std::env::temp_dir());
        assert!(test_begin_install(&state).is_err());
        drop(live);
        let _install = test_begin_install(&state).unwrap();
    }

    #[test]
    fn agent_update_defers_app_install_without_consuming_the_download() {
        let _test = EngineHold::new();
        let (state, _) = crate::concurrent_task_tests::test_state();
        let mut download = Some("verified");
        let mut take = || download.take().ok_or_else(|| "already taken".to_string());
        let agent = crate::agent_updates::reserve_install(&state).unwrap();
        assert!(matches!(claim_resource(&state, "2", &mut take), Err(AdmissionError::Busy(_))));
        assert!(!installing());
        drop(agent);
        let (_app, bytes) = claim_resource(&state, "2", take).unwrap();
        assert_eq!(bytes, "verified");
    }

    #[test]
    fn app_install_defers_agent_update_without_taking_the_slot() {
        let _test = EngineHold::new();
        let (state, _) = crate::concurrent_task_tests::test_state();
        let app = test_begin_install(&state).unwrap();
        assert_eq!(crate::agent_updates::reserve_install(&state).err().as_deref(),
            Some("PandaCode is installing an update. Try again after it restarts."));
        crate::agent_updates::ensure_not_installing().unwrap();
        drop(app);
        let _agent = crate::agent_updates::reserve_install(&state).unwrap();
    }

    #[test]
    fn agent_at_admission_keeps_the_verified_resource() {
        struct File;
        impl tauri::Resource for File {}
        let _test = EngineHold::new();
        let (state, _) = crate::concurrent_task_tests::test_state();
        let mut table = tauri::ResourceTable::default();
        let rid = table.add(File);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        crate::run_requests::lock_agents(&state.agents).unwrap().insert("live".into(), crate::RunningAgent::new(tx, Default::default()));
        let result = claim_resource(&state, "2", || table.take::<File>(rid).map_err(|e| e.to_string()));
        assert!(table.has(rid));
        assert!(matches!(result, Err(AdmissionError::Busy(_))));
        assert!(!engines_held());
    }

    #[test]
    fn active_run_prevents_install_and_unwind_reopens_admission() {
        let _test = EngineHold::new();
        let (state, _) = crate::concurrent_task_tests::test_state();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        crate::run_requests::lock_agents(&state.agents).unwrap().insert("live".into(), crate::RunningAgent::new(tx, Default::default()));
        let guard = claim(Owner::Desktop).unwrap();
        assert!(guard.begin_install(&state, "2").is_err());
        assert!(!engines_held());
        crate::run_requests::lock_agents(&state.agents).unwrap().clear();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let claim = guard;
            claim.begin_install(&state, "2").unwrap();
            panic!("interrupted");
        })).is_err());
        crate::check_run_available(&state, &crate::run_requests::lock_agents(&state.agents).unwrap(), "next").unwrap();
        assert!(!engines_held());
    }

    #[test]
    fn failed_helper_stop_aborts_install_and_releases_claim() {
        let _test = EngineHold::new();
        let mut guard = claim(Owner::Desktop).unwrap();
        let error = guard.replace("2", || {
            assert!(engines_held());
            Err("Could not stop the speech helper.".into())
        }, || panic!("install must not run")).unwrap_err();
        assert_eq!(status_json("1")["error"], error);
        assert!(!engines_held());
        assert!(claim(Owner::Phone).is_some());
    }

    #[test]
    fn capabilities_allow_only_updater_check() {
        let config: Value = serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let updater: Vec<_> = config["permissions"].as_array().unwrap().iter()
            .filter_map(|p| p.as_str().or_else(|| p["identifier"].as_str()))
            .filter(|name| name.starts_with("updater:")).collect();
        assert_eq!(updater, ["updater:allow-check"]);
    }

    #[test]
    fn an_unpublished_status_answers_this_build_and_how_it_was_installed() {
        let state = HostUpdateState::default();
        let status = state.to_json("0.3.161", false);
        assert_eq!(status["currentVersion"], "0.3.161");
        assert_eq!(status["update"], Value::Null);
        assert_eq!(status["installable"], false, "how this copy was installed, as Rust decided");
        assert_eq!(status["restarting"], false);
        assert_eq!(status["error"], Value::Null);
    }

    #[test]
    fn a_pending_update_is_a_version_object_and_other_fields_survive() {
        let state = HostUpdateState { current: "0.3.161".into(), pending: Some("0.3.162".into()), install: Some(1), desktop_busy: false, error: None, published: true };
        let status = state.to_json("9.9.9", true);
        assert_eq!(status["currentVersion"], "0.3.161", "the published version, not the fallback");
        assert_eq!(status["update"], json!({"version": "0.3.162"}));
        assert_eq!(status["installable"], true);
        assert_eq!(status["restarting"], true);
        assert_eq!(status["error"], Value::Null);
    }

    #[test]
    fn an_error_status_carries_the_sentence_and_no_update() {
        let state = HostUpdateState { current: "0.3.161".into(), pending: None, install: None, desktop_busy: false, error: Some("Couldn’t check: offline.".into()), published: true };
        let status = state.to_json("0.3.161", true);
        assert_eq!(status["update"], Value::Null);
        assert_eq!(status["error"], "Couldn’t check: offline.");
    }

    #[test]
    fn a_failed_check_records_the_error_and_leaves_no_pending_update() {
        // A pending version from an earlier check must not survive a failure: it may be gone.
        let mut state = HostUpdateState { pending: Some("0.3.162".into()), ..Default::default() };
        apply_check(&mut state, "0.3.161", Err("Couldn’t check for updates: offline.".into()));
        assert_eq!(state.pending, None);
        assert_eq!(state.error.as_deref(), Some("Couldn’t check for updates: offline."));
        assert!(state.published);
        assert_eq!(state.current, "0.3.161");

        // A check that finds nothing clears both the pending version and an older error.
        let mut state = HostUpdateState { pending: Some("0.3.162".into()), error: Some("old".into()), ..Default::default() };
        apply_check(&mut state, "0.3.161", Ok(None));
        assert_eq!((state.pending, state.error), (None, None));

        // A found version becomes the pending update.
        let mut state = HostUpdateState::default();
        apply_check(&mut state, "0.3.161", Ok(Some("0.3.162".into())));
        assert_eq!(state.pending.as_deref(), Some("0.3.162"));
    }

    #[test]
    fn a_failed_install_stops_the_restart_and_records_why() {
        let _test = test_lock();
        claim(Owner::Desktop).unwrap().fail("Couldn’t install PandaCode: disk full.");
        assert!(!read(HostUpdateState::restarting));
        assert_eq!(status_json("1")["error"], "Couldn’t install PandaCode: disk full.");
    }

    #[test]
    fn published_text_is_cut_to_what_a_page_can_show() {
        let mut state = HostUpdateState::default();
        apply_check(&mut state, &"9".repeat(200), Ok(Some("1".repeat(200))));
        assert_eq!(state.current.len(), MAX_VERSION);
        assert_eq!(state.pending.as_ref().map(String::len), Some(MAX_VERSION));
        let mut state = HostUpdateState::default();
        apply_check(&mut state, "1", Err("e".repeat(2_000)));
        assert_eq!(state.error.as_ref().map(String::len), Some(MAX_ERROR));
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn the_shared_check_is_published_before_the_first_caller_resumes() {
        let _test = test_lock();
        update(|state| apply_check(state, "1", Ok(None)));
        let gate = CheckGate::default();
        let (release, released) = tokio::sync::oneshot::channel();
        let (resume, resumed) = tokio::sync::oneshot::channel();
        let first = async {
            let outcome = gate.run("1", async {
                released.await.unwrap();
                Ok(Some("2".to_owned()))
            }).await.unwrap();
            resumed.await.unwrap();
            assert_eq!(outcome, Ok(Some("2".into())));
        };
        let second = async {
            assert!(gate.run("1", async { panic!("duplicate check") }).await.is_none());
            let pending = read(|state| state.pending.clone());
            resume.send(()).unwrap();
            pending
        };
        // Poll both callers before allowing the request to finish.
        let (_, shared, _) = tokio::join!(biased; first, second, async { release.send(()).unwrap() });
        assert_eq!(shared.as_deref(), Some("2"));
        // A caller after the check ran starts a new one.
        assert_eq!(gate.run("1", async { Ok(None) }).await, Some(Ok(None)));
    }

    #[test]
    fn phone_download_excludes_desktop_without_holding_helpers() {
        let _test = EngineHold::new();
        publish("1".into(), Some("2".into()), None, Some("ready".into()));
        let phone = claim(Owner::Phone).unwrap();
        assert!(claim(Owner::Desktop).is_none());
        assert!(!engines_held());
        phone.fail("offline");
        assert_eq!(status_json("1")["error"], "offline");
        let desktop = claim(Owner::Desktop).unwrap();
        desktop.hold("2");
        assert!(engines_held());
        assert!(claim(Owner::Phone).is_none());
        publish("1".into(), None, None, Some("idle".into()));
        assert!(engines_held(), "native install survives page reload");
        assert_eq!(status_json("1")["update"]["version"], "2");
        assert_eq!(status_json("1")["restarting"], true);
        drop(desktop);
        assert!(!engines_held());
        assert!(claim(Owner::Phone).is_some());
    }

    #[test]
    fn desktop_claim_precedes_hold_and_cancellation_hands_back_to_phone() {
        let _test = EngineHold::new();
        let desktop = claim(Owner::Desktop).unwrap();
        assert!(!engines_held());
        assert!(claim(Owner::Phone).is_none());
        drop(desktop);
        publish("1".into(), None, None, Some("idle".into()));
        let phone = claim(Owner::Phone).unwrap();
        phone.hold("2");
        assert!(engines_held());
        assert!(claim(Owner::Desktop).is_none());
        phone.withdrawn();
        assert!(!engines_held());
        assert_eq!(status_json("1")["update"], Value::Null);
        assert_eq!(status_json("1")["restarting"], false);
    }

    #[test]
    fn a_reload_or_stale_release_cannot_end_the_next_install() {
        let _test = EngineHold::new();
        publish("1".into(), Some("2".into()), None, Some("installing".into()));
        publish("1".into(), None, None, Some("idle".into()));
        let first = claim(Owner::Phone).unwrap();
        let stale = InstallClaim { id: first.id, owner: first.owner };
        drop(first);
        let phone = claim(Owner::Phone).unwrap();
        phone.hold("2");
        publish("1".into(), None, None, Some("idle".into()));
        stale.fail("old failure");
        assert!(engines_held());
        assert!(claim(Owner::Desktop).is_none());
        assert_eq!(status_json("1")["error"], Value::Null);
        drop(phone);
        assert!(!engines_held());
    }

    #[test]
    fn only_one_caller_can_claim_the_restart() {
        let _tests = test_lock();
        let first = claim(Owner::Phone).unwrap();
        assert!(read(HostUpdateState::restarting));
        assert!(claim(Owner::Phone).is_none(), "a second caller must not start another install");
        // A failed install hands it back, so a phone can ask again.
        first.fail("Couldn’t install PandaCode.");
        assert!(!read(HostUpdateState::restarting));
        assert!(claim(Owner::Phone).is_some());
    }

    #[test]
    fn publishing_records_what_the_page_knows() {
        let _tests = test_lock();
        // A page that has not read its version yet publishes an empty `current` first: the status
        // answers this build's version rather than going blank.
        publish(String::new(), None, None, None);
        assert_eq!(status_json("9.9.9")["currentVersion"], "9.9.9");

        publish("0.3.161".into(), Some("0.3.162".into()), None, Some("available".into()));
        let status = status_json("9.9.9");
        assert_eq!(status["currentVersion"], "0.3.161");
        assert_eq!(status["update"], json!({"version": "0.3.162"}));
        assert_eq!(status["installable"], install_supported_now());
        assert_eq!(status["error"], Value::Null);
        assert_eq!(installable_now(), install_supported_now());

        // A later publish with a found version cleared and an error records both, and keeps the
        // version it already knew instead of blanking it.
        publish(String::new(), None, Some("Couldn’t check: offline.".into()), Some("error".into()));
        let status = status_json("9.9.9");
        assert_eq!(status["currentVersion"], "0.3.161");
        assert_eq!(status["update"], Value::Null);
        assert_eq!(status["error"], "Couldn’t check: offline.");
    }

    /// A page cannot tell Rust this copy can install (#469): whatever it sends, the status and the
    /// restart plan read `install_supported` alone.
    #[test]
    fn a_publisher_cannot_spoof_installability() {
        let _tests = test_lock();
        // The command takes no `installable` argument: a page's extra key binds to nothing.
        publish("0.3.161".into(), Some("0.3.162".into()), None, None);
        assert_eq!(status_json("9.9.9")["installable"], install_supported_now());
        assert_eq!(installable_now(), install_supported_now());
        assert_eq!(HostUpdateState::default().to_json("1", false)["installable"], false);
        assert_eq!(HostUpdateState { published: true, ..Default::default() }.to_json("1", true)["installable"], true);
    }

    /// While the desktop's updater downloads or installs, a phone cannot claim a second install;
    /// once the page reports it settled (ready, failed or current), it can again.
    #[test]
    fn the_desktops_own_download_or_install_holds_off_a_phone_restart() {
        let _tests = test_lock();
        for phase in ["downloading", "installing"] {
            publish("0.3.161".into(), Some("0.3.162".into()), None, Some(phase.into()));
            assert!(read(|state| state.desktop_busy), "{phase}");
            assert!(claim(Owner::Phone).is_none(), "{phase}: the desktop owns the install");
            assert!(!read(HostUpdateState::restarting), "{phase}");
        }
        for phase in [None, Some("ready"), Some("error"), Some("available"), Some("current")] {
            publish("0.3.161".into(), Some("0.3.162".into()), None, phase.map(Into::into));
            assert!(!read(|state| state.desktop_busy), "{phase:?}");
        }
        assert!(claim(Owner::Phone).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_page_download_drops_the_transfer_after_a_minute_without_data() {
        let started = tokio::time::Instant::now();
        let (sender, mut receiver) = tokio::sync::oneshot::channel::<()>();
        let result = page_download(|_| {}, async move |mut chunk| {
            tokio::time::sleep(DOWNLOAD_IDLE / 2).await;
            chunk.report(1, None);
            tokio::time::sleep(DOWNLOAD_IDLE * 2).await;
            sender.send(()).unwrap();
            Ok(vec![])
        }).await;
        assert_eq!(result.unwrap_err(), "Update download stalled.");
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(90));
        assert_eq!(receiver.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed));
    }

    #[tokio::test(start_paused = true)]
    async fn page_chunks_keep_the_download_alive_even_when_the_percentage_does_not_change() {
        let mut reports = vec![];
        let result = page_download(|percent| reports.push(percent), async |mut chunk| {
            for size in [1, 1, 1, 997] {
                tokio::time::sleep(DOWNLOAD_IDLE / 2).await;
                chunk.report(size, Some(1000));
            }
            Ok(vec![1])
        }).await;
        assert_eq!(result, Ok(vec![1]));
        assert_eq!(reports, [0, 100]);
    }

    #[tokio::test(start_paused = true)]
    #[allow(clippy::await_holding_lock)]
    async fn stalled_phone_download_releases_the_claim() {
        let _test = EngineHold::new();
        let phone = claim(Owner::Phone).unwrap();
        let progress = tokio::sync::Notify::new();
        let transfer = async {
            progress.notify_one();
            tokio::time::sleep(DOWNLOAD_IDLE * 2).await;
            Ok(())
        };
        let error = phone_download(&progress, transfer).await.unwrap_err();
        phone.fail(&error);
        assert_eq!(status_json("1")["error"], "Update download stalled.");
        assert!(!engines_held());
        assert!(claim(Owner::Desktop).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn moving_phone_download_has_no_total_limit() {
        let progress = tokio::sync::Notify::new();
        let transfer = async {
            for _ in 0..5 {
                tokio::time::sleep(DOWNLOAD_IDLE / 2).await;
                progress.notify_one();
            }
            Ok(5)
        };
        assert_eq!(phone_download(&progress, transfer).await, Ok(5));
    }
}
