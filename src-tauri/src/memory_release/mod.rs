//! Idle memory release for PandaCode's own web content processes.
//!
//! After agent streams the web content process keeps ≈65 MB of caches, JIT code and backing
//! stores that WebKit gives back only under memory pressure, which a roomy Mac never reaches.
//! WebKit's `org.WebKit.lowMemory` notification releases them, but it is system-wide: every
//! WebKit process on the Mac reacts. This module asks only PandaCode's web views, through their
//! own pages, once agent streams have been quiet for `QUIET` and the user is not typing, clicking
//! or scrolling. While nothing is armed the watcher sleeps until output or a page report wakes it
//! (`WAKE`); it ticks every `TICK` only while a release is pending.
//! When the last turn tears down, an explicit wake starts the shorter post-turn settle at the
//! teardown timestamp. The input and foreground gates still apply. After a background release,
//! the final turn's release can use the shorter `BACKGROUND_FOLLOWUP_INTERVAL` cooldown.
//!
//! A second, narrower path releases while agent streams continue, as long as none of them is on
//! screen: the main window's page reports which threads it shows (`FOREGROUND_EVENT`, sent on
//! every thread open, creation or switch and, throttled, while streaming text paints). Once that
//! has been still for `BACKGROUND_QUIET` and no visible thread streams, only the main window
//! receives the suspension request. Each streaming burst allows up to two follow-ups after
//! `BACKGROUND_FOLLOWUP_INTERVAL` if more output has arrived since the previous release.
//! Background streams keep arriving as IPC messages, which
//! wait out the release; nothing they draw is on screen. Without a report (another
//! platform, the browser preview) the path stays off.
//!
//! Before either release the page is asked to let go of what it keeps for threads that are not
//! visible (`SHED_EVENT`), so the collection that follows reclaims it. After a successful release,
//! the watcher also passively checkpoints the WAL and shrinks the SQLite page cache if the store
//! is available, then trims the native allocator.
//!
//! The release uses WebKit SPI, each checked with `respondsToSelector:` first, so a missing
//! method is a no-op. Present on macOS 26 (checked through the Objective-C runtime):
//! - `-[WKWebView _processWillSuspendImminentlyForTesting]` + `_processDidResumeForTesting`: the
//!   page's process runs WebKit's suspension path, which releases memory as critical pressure
//!   does (`releaseMemory(Critical::Yes, Synchronous::Yes)`: caches, JIT code, a full GC,
//!   malloc relief) and freezes its layer trees; the resume right after it unfreezes them. Both
//!   only send a message to that page's own process; nothing else on the Mac is told.
//! - `-[WKProcessPool _garbageCollectJavaScriptObjectsForTesting]`: a full JavaScript GC in the
//!   pool's (PandaCode's) web processes. All-views releases queue it before cache eviction and
//!   suspension when available, and use it as a fallback. Main-only releases use suspension.
//! - `-[WKWebView _clearBackForwardCache]`: drops cached pages; nothing is cached for a
//!   single-page app, so it is cheap and only matters for in-app browser views.
//! - `-[WKProcessPool _hasAudibleMediaActivity]`: no release while a page plays sound.
//!
//! Not present on macOS 26: `_sendMemoryPressureEvent`, `_simulateMemoryPressure` and any other
//! direct memory-pressure SPI on WKWebView, WKProcessPool or WKWebsiteDataStore.
//!
//! WebKit releases memory on a suspension only once per page entering a window: macOS 26's
//! `WebProcess::prepareToSuspend` calls `releaseMemory` only while a per-process flag is set, which
//! `WebProcess::pageDidEnterWindow` sets and every suspension clears (read from the shipped
//! WebKit; WebKit's `ProcessSuspension` log shows `releaseMemory: BEGIN` on the first suspension
//! only). So only the first release after launch freed anything. Before each suspension a hidden
//! 1×1 helper web view, created once per web view as its `_relatedWebView` (same web content process,
//! empty user content controller, no script, never shown), is added to the window and
//! the suspension waits for that activity-state change (`_doAfterActivityStateUpdate:`): the
//! helper page entering a window sets the flag again. A minimised or occluded window may never
//! send that update: after `HELPER_WAIT` the helper is detached. All-views releases fall back to
//! JavaScript GC; main-only releases retry later. The visible page, its focus and its input
//! are never touched. Incoming IPC events do not undo the release: they queue behind the resume
//! and only allocate again what they need.
//!
//! A release counts as done (disarming the policy and starting `MIN_INTERVAL`) only once the main
//! thread has actually sent the suspension; a release held off at the last check retries with
//! capped exponential backoff, at most six failed attempts per idle episode. Only new output, a
//! stream starting or ending, foreground activity or the window becoming visible again resets
//! that budget. A main-only release that finds its window covered is one such failed attempt, so
//! a stream under a covered window costs a few attempts, not a shed every few seconds for as long
//! as it lasts; once the budget is spent the watcher waits the stream out instead of re-reading
//! the registry per token. An all-views release on a covered window runs only the JavaScript GC
//! (the helper never gets its activity-state update there); the suspension is then owed, and the
//! page becoming visible again allows exactly one more release for it. Each label permits one
//! helper and timer at a time. Permanently missing release SPI stops further attempts after the
//! first JS cache shed, and output then stops waking the watcher at all. Every skip is logged with
//! its reason with `PANDACODE_MEMORY_RELEASE_LOG=1`.
//!
//! Why the background release cannot stall a visible stream: it runs only when nothing on screen
//! streamed, switched or painted streaming text for `BACKGROUND_QUIET`, and no key or mouse button went down
//! and the wheel did not scroll within `TYPING_WITHIN`, by the HID clocks or by the page's own
//! report of its last trusted input (the quiet path waits for all three too). This is checked on the tick, again after the shed grace, and a last time
//! on the main thread right before the suspension is sent, after the helper's activity-state round
//! trip. The suspend and resume are two consecutive messages sent in one main-thread turn on the
//! page's own connection, so nothing interleaves: the page's layer trees are frozen only while
//! that process runs the release itself, and events for hidden threads wait behind it and draw
//! nothing visible.
//!
//! Layout: `policy` holds the pure decisions (when to release, what holds it off) and their
//! tests; `macos` the WebKit SPI and the helper web view; this file wires them to the app.

mod policy;
#[cfg(target_os = "macos")]
mod macos;

pub(crate) use policy::{Activity, OutputClock, ACTIVE_WITHIN};
#[cfg(target_os = "macos")]
use policy::{
    combine, output_sequence, pace, pointer_idle_with, release_scope, reported, run_attempt, typing_idle_with, Decision, Handoff, Outcome,
    Pace, Policy, Signals, Skip, HELPER_WAIT, OCCLUDED_TICK, TICK, WAKE,
};

use std::collections::HashSet;
#[cfg(target_os = "macos")]
use std::sync::Mutex;
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

/// The page's report of what the main window shows and when it last saw trusted input
/// (`{ visible: string[], painting: boolean, inputMs: number | null }`).
const FOREGROUND_EVENT: &str = "memory-release://foreground";
/// Asks the page to drop what it keeps for threads that are not visible, just before a release.
const SHED_EVENT: &str = "memory-release://shed";
/// How long the page gets to drop those references before the release collects.
const SHED_GRACE: Duration = Duration::from_millis(300);
/// Delay after `SHED_EVENT` before queueing a pre-grace JS GC, leaving the rest of `SHED_GRACE`
/// for JSC to collect detached DOM trees and WeakRefs before suspension reclaims pages.
#[cfg(target_os = "macos")]
const SHED_PRE_GC_WAIT: Duration = Duration::from_millis(50);
/// The only web view the background path releases: the one that reports what it shows.
const MAIN_WEBVIEW: &str = "main";
/// How long the watcher waits for the main thread (and the helper's activity-state round trip)
/// before it withdraws the release; a withdrawn release is a skip and stays armed.
const MAIN_WAIT: Duration = Duration::from_secs(3);

fn log_on() -> bool {
    crate::memory::log_enabled()
}

// Carries a completion across watcher sleeps and registry removal. The generation prevents an
// old completion from shortening the settle of a later burst.
#[cfg(target_os = "macos")]
static FINISHED_TURN: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// Wakes the watcher after the final run has left the registry and dropped its buffers.
#[cfg(target_os = "macos")]
pub(crate) fn notify_turn_finished() {
    if let Ok(mut pending) = FINISHED_TURN.lock() {
        *pending = Some((Instant::now(), output_sequence()));
    }
    WAKE.wake();
}

/// Threads that sent output within `ACTIVE_WITHIN`; None when the registry cannot be read.
fn streaming_sessions(app: &tauri::AppHandle) -> Option<HashSet<String>> {
    use tauri::Manager;
    let state = app.try_state::<crate::AppState>()?;
    let now = crate::storage::now();
    let within = ACTIVE_WITHIN.as_millis() as i64;
    policy::registry_snapshot(&state.agents, |agents| {
        agents.iter().filter(|(_, agent)| agent.output.silent_for(now) < within).map(|(id, _)| id.clone()).collect()
    })
}

/// True once shutdown has begun (`state.shutdown != 0`) or app state is gone.
#[cfg(target_os = "macos")]
pub(super) fn app_shutting_down(app: &tauri::AppHandle) -> bool {
    use std::sync::atomic::Ordering;
    use tauri::Manager;
    app.try_state::<crate::AppState>().is_none_or(|state| state.shutdown.load(Ordering::SeqCst) != 0)
}

/// Wakes the idle watcher when the app enters shutdown (`ExitRequested` or `Exit`).
pub(crate) fn notify_shutdown() {
    policy::WAKE.wake();
}

/// Rechecks shutdown, input and output, narrowing an all-view release if only hidden output resumed.
/// Called after the shed grace, before any web view jobs are queued.
#[cfg(target_os = "macos")]
fn scope_now(app: &tauri::AppHandle, background: bool) -> Result<bool, Skip> {
    if app_shutting_down(app) {
        return Err(Skip::Shutdown);
    }
    let streaming = streaming_sessions(app);
    let now = Instant::now();
    let (foreground, page_input) = {
        let reports = reported();
        (reports.foreground(now, streaming.as_ref()), reports.input_idle(now))
    };
    release_scope(
        app_shutting_down(app),
        background,
        streaming.as_ref().map(|sessions| !sessions.is_empty()),
        foreground,
        typing_idle_with(macos::typing_idle(), page_input),
        macos::pointer_idle(),
    )
}

/// On the main thread, a queued job must still be safe for its original scope. A narrowing
/// here skips the job: secondary web views may already be queued, so retry on the next tick.
#[cfg(target_os = "macos")]
fn hold_now(app: &tauri::AppHandle, background: bool) -> Option<Skip> {
    match scope_now(app, background) {
        Ok(scope) if scope == background => None,
        Ok(_) => Some(Skip::Visible),
        Err(skip) => Some(skip),
    }
}

/// Starts the idle watcher (macOS; elsewhere a no-op). `activity` is asked once per `TICK`.
pub(crate) fn start(app: &tauri::AppHandle, activity: fn(&tauri::AppHandle) -> Activity) {
    #[cfg(target_os = "macos")]
    {
        use crate::memory::log_elapsed_ms;
        use tauri::Listener;
        let log = log_on();
        app.listen_any(FOREGROUND_EVENT, move |event| {
            if let Err(error) = reported().note(event.payload(), Instant::now()) {
                if log {
                    eprintln!("[memory-release] elapsed_ms={} {error}", log_elapsed_ms());
                }
            }
        });
        let app = app.clone();
        let spawned = std::thread::Builder::new().name("memory-release".into()).spawn(move || {
            let mut policy = Policy::default();
            // The output event kind that last armed the release, for the log.
            let mut armed_by = String::from("-");
            // Launch arms nothing: wait for the first output or page report.
            let mut next = Pace::UntilWoken;
            loop {
                match next {
                    Pace::Tick => std::thread::sleep(TICK),
                    Pace::Occluded => WAKE.wait_occluded(OCCLUDED_TICK),
                    Pace::UntilSettled => WAKE.wait_settle(ACTIVE_WITHIN),
                    Pace::UntilWoken => WAKE.wait(),
                }
                // Before reading the signals: anything that arrives from here on wakes the next wait.
                WAKE.clear();
                let streaming = match activity(&app) {
                    Activity::Stopped => return,
                    Activity::Streaming(kind) => {
                        armed_by = kind;
                        true
                    }
                    Activity::Quiet => false,
                };
                let now = Instant::now();
                let sessions = if streaming { streaming_sessions(&app) } else { Some(HashSet::new()) };
                let (foreground, switched, hid, occluded, page_input) = {
                    let mut reports = reported();
                    let foreground = reports.foreground(now, sessions.as_ref());
                    (foreground, reports.take_switched(), reports.take_hid(), reports.is_hidden(), reports.input_idle(now))
                };
                let typing_idle = typing_idle_with(macos::typing_idle(), page_input);
                let signals = Signals {
                    output_sequence: output_sequence(),
                    streaming,
                    foreground,
                    switched,
                    hid,
                    occluded,
                    typing_idle,
                    pointer_idle: macos::pointer_idle(),
                };
                let finished_at = if streaming {
                    None
                } else {
                    FINISHED_TURN.lock().ok().and_then(|mut pending| {
                        pending.take()
                            .filter(|&(_, sequence)| sequence == signals.output_sequence)
                            .map(|(at, _)| at)
                    })
                };
                let decision = policy.tick_with_finish(now, signals, finished_at);
                next = pace(decision, streaming);
                let outcome = matches!(decision, Decision::Release | Decision::ReleaseBackground).then(|| {
                    let (actual, outcome) = attempt(&app, decision == Decision::ReleaseBackground, log);
                    // Use a completion checkpoint so output during the shed or helper wait does
                    // not qualify as output accumulated after the release.
                    next = policy.finish_attempt(Instant::now(), actual, outcome, output_sequence());
                    outcome
                });
                if log {
                    eprintln!(
                        "[memory-release] elapsed_ms={} streaming={streaming} armed_by={armed_by} foreground={foreground:?} switched={switched} hid={hid} occluded={occluded} typing_idle={:.1}s pointer_idle={:.1}s decision={decision:?} outcome={}",
                        log_elapsed_ms(),
                        signals.typing_idle.as_secs_f64(),
                        signals.pointer_idle.as_secs_f64(),
                        outcome.map_or_else(|| "-".to_owned(), |outcome| outcome.to_string())
                    );
                }
                if outcome == Some(Outcome::Skipped(Skip::Shutdown)) || app_shutting_down(&app) {
                    return;
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("PandaCode: could not start the idle memory release: {error}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, activity, log_on, streaming_sessions, SHED_EVENT, SHED_GRACE, FOREGROUND_EVENT, MAIN_WEBVIEW, MAIN_WAIT);
}

/// One release the policy asked for: the page sheds, then (if nothing held it off meanwhile)
/// the main thread releases the web views. The combined outcome decides whether the watcher
/// also releases native memory and whether the policy commits.
#[cfg(target_os = "macos")]
fn attempt(app: &tauri::AppHandle, background: bool, log: bool) -> (Decision, Outcome) {
    use tauri::{Emitter, Manager};
    let (background, outcomes) = run_attempt(
        background,
        || app_shutting_down(app),
        || {
            // The page drops what it keeps for hidden threads, so this release collects it too.
            if let Err(error) = app.emit_to(MAIN_WEBVIEW, SHED_EVENT, ()) {
                eprintln!("PandaCode: idle memory release could not ask the page to shed: {error}");
            }
        },
        || {
            std::thread::sleep(SHED_PRE_GC_WAIT);
            if app_shutting_down(app) {
                return;
            }
            if let Ok(effective_bg) = scope_now(app, background) {
                macos::pre_grace_gc(app, MAIN_WEBVIEW, effective_bg);
            }
            std::thread::sleep(SHED_GRACE.saturating_sub(SHED_PRE_GC_WAIT));
        },
        |bg| scope_now(app, bg),
        |bg| macos::release(app, bg.then_some(MAIN_WEBVIEW)),
    );
    if log {
        for (label, outcome) in &outcomes {
            eprintln!(
                "[memory-release] elapsed_ms={} view={label} background={background} outcome={outcome}",
                crate::memory::log_elapsed_ms()
            );
        }
    }
    let actual = if background { Decision::ReleaseBackground } else { Decision::Release };
    let outcome = combine(&outcomes);
    if outcome.ran() {
        // The main-thread release already reclaimed parked AppKit overlays. Give up the
        // store lock on this watcher thread before trimming the allocator.
        if let Some(state) = app.try_state::<crate::AppState>() {
            if let Ok(store) = state.store.try_lock() {
                let result = store.release_memory();
                drop(store);
                if log {
                    eprintln!(
                        "[memory-release] elapsed_ms={} native source=webview sqlite_release={result:?}",
                        crate::memory::log_elapsed_ms(),
                    );
                }
            }
        }
        crate::memory::release(log, "webview");
    }
    (actual, outcome)
}

/// Drops native helper state for a closed webview, on the main thread that owns it.
pub(crate) fn evict(app: &tauri::AppHandle, label: &str) {
    #[cfg(target_os = "macos")]
    {
        let label = label.to_owned();
        if let Err(error) = app.run_on_main_thread(move || macos::evict(&label)) {
            eprintln!("PandaCode: could not evict the idle memory release helper: {error}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, label);
}
