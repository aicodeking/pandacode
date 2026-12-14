//! macOS side of the idle memory release: the WebKit SPI calls and the HID input clocks. The
//! page's own input clock arrives with its reports (`Reported::input_idle`). See the parent module
//! for why each piece exists.

use super::{Handoff, Outcome, Skip, MAIN_WAIT};
use super::policy::{pool_gc_allowed, release_method, view_can_release, ReleaseMethod};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{msg_send, sel};
use objc2_app_kit::{NSView, NSWindowOcclusionState};
use objc2_web_kit::WKWebView;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Manager;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}
/// `kCGEventSourceStateHIDSystemState`: hardware events, not ones apps post to the session.
const HID_SYSTEM_STATE: i32 = 1;
/// `kCGEventKeyDown`.
const KEY_DOWN: u32 = 10;

/// Time since the last hardware key press. Combined session state with any input type (the
/// earlier gate) also counts pointer moves, so a mouse merely moving would keep it below the
/// threshold forever. Typing that never passes the HID system (Screen Sharing, text expanders,
/// Switch Control) is caught by the page's own input clock instead (`typing_idle_with`).
pub(super) fn typing_idle() -> Duration {
    since_last(KEY_DOWN)
}

/// Time since the last mouse-button press or scroll-wheel event (`POINTER_EVENTS`): a click may
/// be opening a streaming thread, and a scroll means the user is reading.
pub(super) fn pointer_idle() -> Duration {
    super::pointer_idle_with(since_last)
}

fn since_last(event_type: u32) -> Duration {
    // SAFETY: a pure CoreGraphics query with constant arguments; it reads no app state.
    let seconds = unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, event_type) };
    if seconds.is_finite() && seconds > 0.0 {
        Duration::from_secs_f64(seconds)
    } else {
        Duration::ZERO
    }
}

fn responds(object: &AnyObject, selector: Sel) -> bool {
    // SAFETY: `respondsToSelector:` is NSObject API on every Objective-C object WebKit returns.
    unsafe { msg_send![object, respondsToSelector: selector] }
}

/// One web view's release, carried from the watcher to the main thread. It reports exactly one
/// outcome, unless the watcher withdrew it first.
struct Job {
    app: tauri::AppHandle,
    view: Retained<WKWebView>,
    background: bool,
    handoff: Arc<Handoff>,
    index: usize,
    outcomes: Sender<(usize, Outcome)>,
}

impl Job {
    /// On the main thread: the last checks and the release itself.
    fn fire(self, label: &str) {
        if !self.handoff.claim() {
            return; // Withdrawn: the watcher counted it as a skip and retries.
        }
        let sequence = super::output_sequence();
        let outcome = if super::app_shutting_down(&self.app) {
            Outcome::Skipped(Skip::Shutdown)
        } else if let Err(skip) = check_view_occlusion(label, &self.view, sequence) {
            Outcome::Skipped(skip)
        } else if audible(&self.view) {
            Outcome::Skipped(Skip::Audible)
        } else if let Some(skip) = super::hold_now(&self.app, self.background) {
            Outcome::Skipped(skip)
        } else {
            match release_page(&self.app, &self.view, self.background) {
                Ok(method) => {
                    note_view_released(label, &self.view, sequence);
                    // Drop parked AppKit overlays before the watcher trims the native allocator.
                    crate::native_composer::reclaim_idle();
                    Outcome::Ran(method)
                }
                Err(skip) => Outcome::Skipped(skip),
            }
        };
        let _ = self.outcomes.send((self.index, outcome));
    }
}

/// For an all-views release, queues JS GC on `label`'s `WKProcessPool` during `SHED_GRACE`,
/// giving JSC time to collect the DOM trees and WeakRefs the shed detached before the release.
/// Re-checks shutdown, occlusion, audible media, input/visibility holds and SPI eligibility on the
/// main thread so GC never runs while the user is active or shutting down.
pub(super) fn pre_grace_gc(app: &tauri::AppHandle, label: &str, background: bool) {
    if !pool_gc_allowed(super::app_shutting_down(app), background) {
        return;
    }
    let Some(webview) = app.get_webview(label) else { return };
    let app = app.clone();
    let label = label.to_owned();
    let _ = webview.with_webview(move |platform| {
        if super::app_shutting_down(&app) {
            return;
        }
        // SAFETY: Tauri documents inner() as the live WKWebView; it is retained here, on the main
        // thread, for the duration of the check and GC message.
        let Some(view) = (unsafe { Retained::retain(platform.inner().cast::<WKWebView>()) }) else {
            return;
        };
        if check_view_occlusion(&label, &view, super::output_sequence()).is_err() {
            return;
        }
        if audible(&view) || super::hold_now(&app, background).is_some() {
            return;
        }
        // SAFETY: every selector is checked with respondsToSelector: first; all take no arguments
        // and return void or an object, matching the declared return types.
        unsafe {
            let configuration = view.configuration();
            let pool: Option<Retained<AnyObject>> = msg_send![&*configuration, processPool];
            let Some(pool) = pool.filter(|pool| responds(pool, sel!(_garbageCollectJavaScriptObjectsForTesting))) else {
                return;
            };
            if pool_gc_allowed(super::app_shutting_down(&app), background) {
                let _: () = msg_send![&*pool, _garbageCollectJavaScriptObjectsForTesting];
            }
        }
    });
}

/// Asks every PandaCode web view's own process (or only the `only` view's) to release memory
/// and waits (at most `MAIN_WAIT`, then withdraws) for what each one did. The work runs on the
/// main thread (`with_webview`), where WebKit must be called. Labels pair with outcomes.
pub(super) fn release(app: &tauri::AppHandle, only: Option<&str>) -> Vec<(String, Outcome)> {
    if super::app_shutting_down(app) {
        return vec![("-".to_owned(), Outcome::Skipped(Skip::Shutdown))];
    }
    let start_sequence = super::output_sequence();
    let (sender, receiver) = mpsc::channel();
    let mut pending: Vec<(String, Arc<Handoff>, Option<Outcome>)> = Vec::new();
    for (label, webview) in app.webviews() {
        if only.is_some_and(|only| only != label) {
            continue;
        }
        let handoff = Arc::new(Handoff::default());
        let (index, outcomes, job_handoff, job_label) = (pending.len(), sender.clone(), handoff.clone(), label.clone());
        let (app, background) = (app.clone(), only.is_some());
        let result = webview.with_webview(move |platform| {
            if super::app_shutting_down(&app) {
                if job_handoff.claim() {
                    let _ = outcomes.send((index, Outcome::Skipped(Skip::Shutdown)));
                }
                return;
            }
            // SAFETY: Tauri documents inner() as the live WKWebView; it is retained here, on
            // the main thread, for as long as the release needs it.
            let Some(view) = (unsafe { Retained::retain(platform.inner().cast::<WKWebView>()) }) else {
                if job_handoff.claim() {
                    let _ = outcomes.send((index, Outcome::Skipped(Skip::NoView)));
                }
                return;
            };
            Job { app, view, background, handoff: job_handoff, index, outcomes }.fire(&job_label);
        });
        let early = result.err().map(|error| {
            handoff.expire();
            eprintln!("PandaCode: idle memory release skipped the {label} view: {error}");
            Outcome::Skipped(Skip::Webview)
        });
        pending.push((label, handoff, early));
    }
    drop(sender);
    let outcomes = collect(&receiver, pending);
    if only.is_none() && outcomes.iter().any(|(_, outcome)| outcome.ran()) {
        LAST_ALL_RELEASE_SEQ.fetch_max(start_sequence, Ordering::SeqCst);
    }
    outcomes
}

/// Waits for each view's outcome. At `MAIN_WAIT` it withdraws what the main thread has not
/// started; what it already claimed reports right after its message sends.
fn collect(receiver: &Receiver<(usize, Outcome)>, mut pending: Vec<(String, Arc<Handoff>, Option<Outcome>)>) -> Vec<(String, Outcome)> {
    let deadline = Instant::now() + MAIN_WAIT;
    let mut withdrawn = false;
    while pending.iter().any(|(_, _, outcome)| outcome.is_none()) {
        let wait = if withdrawn { MAIN_WAIT } else { deadline.saturating_duration_since(Instant::now()) };
        match receiver.recv_timeout(wait) {
            Ok((index, outcome)) => pending[index].2 = Some(outcome),
            Err(RecvTimeoutError::Timeout) if !withdrawn => {
                withdrawn = true;
                // A main-thread job claiming the handoff just before the MAIN_WAIT withdrawal still
                // releases, may be recorded as NoView or Expired, and costs at most one redundant
                // retry, bounded by MAX_ATTEMPTS. This is intended.
                for (_, handoff, outcome) in pending.iter_mut().filter(|(_, _, outcome)| outcome.is_none()) {
                    if handoff.expire() {
                        *outcome = Some(Outcome::Skipped(Skip::Expired));
                    }
                }
            }
            Err(_) => break,
        }
    }
    pending.into_iter().map(|(label, _, outcome)| (label, outcome.unwrap_or(Outcome::Skipped(Skip::NoView)))).collect()
}

static LAST_ALL_RELEASE_SEQ: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Per label: the view address and the output sequence at its last completed release. Main thread only.
    static RELEASED_OUTPUT: RefCell<HashMap<String, (usize, u64)>> = RefCell::new(HashMap::new());
}

fn view_occluded(view: &NSView) -> bool {
    view.isHiddenOrHasHiddenAncestor()
        || view.window().is_none_or(|window| !window.occlusionState().contains(NSWindowOcclusionState::Visible))
}

fn check_view_occlusion(label: &str, view: &Retained<WKWebView>, current_output: u64) -> Result<(), Skip> {
    let owner = Retained::as_ptr(view) as usize;
    let all_released = LAST_ALL_RELEASE_SEQ.load(Ordering::SeqCst);
    let view_released = RELEASED_OUTPUT.with_borrow(|released| {
        released.get(label).filter(|(served, _)| *served == owner).map_or(0, |(_, seq)| *seq)
    });
    view_can_release(view_occluded(view), current_output, view_released.max(all_released))
}

fn note_view_released(label: &str, view: &Retained<WKWebView>, sequence: u64) {
    let owner = Retained::as_ptr(view) as usize;
    RELEASED_OUTPUT.with_borrow_mut(|released| {
        let entry = released.entry(label.to_owned()).or_insert((owner, 0));
        if entry.0 == owner {
            entry.1 = entry.1.max(sequence);
        } else {
            *entry = (owner, sequence);
        }
    });
}

/// A closed web view's release bookkeeping goes with it, so a new view reusing the label starts
/// from launch.
pub(super) fn evict(label: &str) {
    RELEASED_OUTPUT.with_borrow_mut(|released| {
        released.remove(label);
    });
}

/// The pool's (PandaCode's) pages play sound: no release then.
fn audible(view: &WKWebView) -> bool {
    // SAFETY: on the main thread; the selector is checked first and returns BOOL.
    unsafe {
        let configuration = view.configuration();
        let pool: Option<Retained<AnyObject>> = msg_send![&*configuration, processPool];
        pool.is_some_and(|pool| responds(&pool, sel!(_hasAudibleMediaActivity)) && msg_send![&*pool, _hasAudibleMediaActivity])
    }
}

/// Sends the release: pool-wide JavaScript GC for an all-views release where WebKit has it, and the
/// back-forward cache drop. Never suspends the web content process: a forced suspension makes
/// WebKit hide the page until its next update, which shows as a blank frame.
fn release_page(app: &tauri::AppHandle, view: &WKWebView, main_only: bool) -> Result<ReleaseMethod, Skip> {
    let object: &AnyObject = view;
    // SAFETY: every selector is checked with respondsToSelector: first; all take no
    // arguments and return void or an object, matching the declared return types.
    unsafe {
        let configuration = view.configuration();
        let pool: Option<Retained<AnyObject>> = msg_send![&*configuration, processPool];
        let gc_pool = pool.filter(|pool| responds(pool, sel!(_garbageCollectJavaScriptObjectsForTesting)));
        let method = release_method(super::app_shutting_down(app), gc_pool.is_some(), main_only)?;
        if let (ReleaseMethod::PoolGc, Some(pool)) = (method, gc_pool) {
            let _: () = msg_send![&*pool, _garbageCollectJavaScriptObjectsForTesting];
        }
        if responds(object, sel!(_clearBackForwardCache)) {
            let _: () = msg_send![object, _clearBackForwardCache];
        }
        Ok(method)
    }
}
