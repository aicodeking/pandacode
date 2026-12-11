//! macOS side of the idle memory release: the WebKit SPI calls, the hidden helper web view
//! that re-arms WebKit's release on suspension (and its timeout), and the HID input clocks. The
//! page's own input clock arrives with its reports (`Reported::input_idle`). See the parent module
//! for why each piece exists.

use super::{Handoff, Outcome, Skip, HELPER_WAIT, MAIN_WAIT};
use super::policy::{evict_label, page_release_method, pool_gc_allowed, reserve_helper, view_can_release, ReleaseMethod};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSView, NSWindowOcclusionState};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::WKWebView;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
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

/// One web view's release, carried from the watcher to the main thread (and through the
/// helper to the activity-state callback). It reports exactly one outcome, unless the
/// watcher withdrew it first.
struct Job {
    app: tauri::AppHandle,
    view: Retained<WKWebView>,
    background: bool,
    handoff: Arc<Handoff>,
    index: usize,
    outcomes: Sender<(usize, Outcome)>,
}

impl Job {
    fn report(&self, outcome: Outcome) {
        let _ = self.outcomes.send((self.index, outcome));
    }

    /// Reports a skip, unless the watcher already withdrew this release.
    fn skip(self, skip: Skip) {
        if self.handoff.claim() {
            self.report(Outcome::Skipped(skip));
        }
    }

    /// The last check and the release itself. `rearmed`: the helper entered the window first.
    fn fire(self, label: &str, rearmed: bool) {
        if !self.handoff.claim() {
            return; // Withdrawn: the watcher counted it as a skip and retries.
        }
        let sequence = super::output_sequence();
        let outcome = if super::app_shutting_down(&self.app) {
            Outcome::Skipped(Skip::Shutdown)
        } else if let Err(skip) = check_view_occlusion(label, &self.view, self.background, sequence) {
            Outcome::Skipped(skip)
        } else if audible(&self.view) {
            Outcome::Skipped(Skip::Audible)
        } else if let Some(skip) = super::hold_now(&self.app, self.background) {
            Outcome::Skipped(skip)
        } else {
            match release_page(&self.app, &self.view, rearmed, self.background) {
                Ok(method) => {
                    note_view_released(label, &self.view, sequence);
                    // Drop parked AppKit overlays before the watcher trims the native allocator.
                    crate::native_composer::reclaim_idle();
                    // Without the helper's re-arm only the GC can run, and an occluded view is why it
                    // was skipped: the suspension is still owed once the view is visible.
                    if !rearmed && view_occluded(&self.view) {
                        Outcome::RanGcOccluded
                    } else {
                        Outcome::Ran { method, rearmed }
                    }
                }
                Err(skip) => Outcome::Skipped(skip),
            }
        };
        self.report(outcome);
    }
}

/// For an all-views release, queues JS GC on `label`'s `WKProcessPool` during `SHED_GRACE`,
/// giving JSC time to collect detached DOM trees and WeakRefs before suspension reclaims pages.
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
        if check_view_occlusion(&label, &view, background, super::output_sequence()).is_err() {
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
            begin(&job_label, Job { app, view, background, handoff: job_handoff, index, outcomes });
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

/// On the main thread: re-arms WebKit's release on suspension through the helper, then
/// releases once the helper's activity-state change has reached the web content process.
/// Without the helper, only all-views releases can fall back to pool-wide JavaScript GC.
fn begin(label: &str, job: Job) {
    if job.handoff.expired() {
        return;
    }
    if super::app_shutting_down(&job.app) {
        return job.skip(Skip::Shutdown);
    }
    if let Some(skip) = super::hold_now(&job.app, job.background) {
        return job.skip(skip);
    }
    if let Err(skip) = check_view_occlusion(label, &job.view, job.background, super::output_sequence()) {
        return job.skip(skip);
    }
    if WAITING.with_borrow(|pending| pending.contains_key(label)) {
        return job.skip(Skip::HelperBusy);
    }
    if !job.background && view_occluded(&job.view) {
        // An occluded window will not deliver the helper's activity-state update: skip creating
        // or attaching the helper and its timer thread, and fire the all-views GC path directly.
        return job.fire(label, false);
    }
    let Some(mtm) = MainThreadMarker::new() else { return job.skip(Skip::Webview) };
    let Some(helper) = helper_for(label, &job.view, mtm) else { return job.fire(label, false) };
    if superview(&helper).is_some() {
        // Left attached by a withdrawn release: detach now (a leave) so the next attach enters.
        helper.removeFromSuperview();
        return job.skip(Skip::HelperBusy);
    }
    let Some(parent) = superview(&job.view) else { return job.fire(label, false) };
    if super::app_shutting_down(&job.app) {
        return job.skip(Skip::Shutdown);
    }
    if let Err(skip) = check_view_occlusion(label, &job.view, job.background, super::output_sequence()) {
        return job.skip(skip);
    }
    let app = job.app.clone();
    let waiting: Waiting = Rc::new(Cell::new(Some((job, helper.clone()))));
    let generation = WAIT_GENERATION.with(|counter| {
        counter.set(counter.get().wrapping_add(1));
        counter.get()
    });
    if !WAITING.with_borrow_mut(|pending| reserve_helper(pending, label, (generation, waiting.clone()))) {
        if let Some((job, _)) = waiting.take() {
            job.skip(Skip::HelperBusy);
        }
        return;
    }
    parent.addSubview(&helper);
    let after_label = label.to_owned();
    let after = RcBlock::new(move || {
        if let Some((job, helper)) = waiting.take() {
            job.fire(&after_label, true);
            helper.removeFromSuperview();
        }
    });
    // SAFETY: `make_helper` checked the selector; it takes a void block and returns void.
    unsafe {
        let _: () = msg_send![&*helper, _doAfterActivityStateUpdate: &*after];
    }
    // A minimised or occluded window may never send the update: give up on it after HELPER_WAIT.
    let timer_label = label.to_owned();
    let timer = std::thread::Builder::new().name("memory-release-helper".into()).spawn(move || {
        std::thread::sleep(HELPER_WAIT);
        let shutting_down = super::app_shutting_down(&app);
        let main = app.clone();
        if let Err(error) = main.run_on_main_thread(move || helper_timed_out(&timer_label, generation)) {
            if !shutting_down && !super::app_shutting_down(&app) {
                eprintln!("PandaCode: idle memory release could not time out its helper: {error}");
            }
        }
    });
    if let Err(error) = timer {
        eprintln!("PandaCode: idle memory release could not start its helper timer: {error}");
        helper_timed_out(label, generation);
    }
}

/// A release waiting for its helper's activity-state update; whichever of the update and the
/// timeout comes first takes it. Main thread only.
type Waiting = Rc<Cell<Option<(Job, Retained<WKWebView>)>>>;

static LAST_ALL_RELEASE_SEQ: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Per label: the helper operation and its outstanding timer, by generation. Main thread only.
    static WAITING: RefCell<HashMap<String, (u64, Waiting)>> = RefCell::new(HashMap::new());
    static WAIT_GENERATION: Cell<u64> = const { Cell::new(0) };
    /// Per label: the view address and the output sequence at its last completed release. Main thread only.
    static RELEASED_OUTPUT: RefCell<HashMap<String, (usize, u64)>> = RefCell::new(HashMap::new());
}

fn view_occluded(view: &NSView) -> bool {
    view.isHiddenOrHasHiddenAncestor()
        || view.window().is_none_or(|window| !window.occlusionState().contains(NSWindowOcclusionState::Visible))
}

fn check_view_occlusion(label: &str, view: &Retained<WKWebView>, main_only: bool, current_output: u64) -> Result<(), Skip> {
    let owner = Retained::as_ptr(view) as usize;
    let all_released = LAST_ALL_RELEASE_SEQ.load(Ordering::SeqCst);
    let view_released = RELEASED_OUTPUT.with_borrow(|released| {
        released.get(label).filter(|(served, _)| *served == owner).map_or(0, |(_, seq)| *seq)
    });
    view_can_release(view_occluded(view), main_only, current_output, view_released.max(all_released))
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

/// On the main thread, `HELPER_WAIT` after attaching: if the update never came, the helper is
/// detached (a leave, so the next attach enters again). Only all-views releases can use GC;
/// main-only attempts stay armed for retry without touching sibling views.
fn helper_timed_out(label: &str, generation: u64) {
    let waiting = WAITING.with_borrow_mut(|pending| match pending.get(label) {
        Some((current, _)) if *current == generation => pending.remove(label).map(|(_, waiting)| waiting),
        _ => None,
    });
    let Some((job, helper)) = waiting.and_then(|waiting| waiting.take()) else { return };
    helper.removeFromSuperview();
    if super::app_shutting_down(&job.app) {
        return job.skip(Skip::Shutdown);
    }
    if super::log_on() {
        eprintln!("[memory-release] view={label} helper update did not come within {}ms: trying scoped release fallback", HELPER_WAIT.as_millis());
    }
    job.fire(label, false);
}

fn superview(view: &NSView) -> Option<Retained<NSView>> {
    // SAFETY: on the main thread (every caller runs in `with_webview` or a WebKit callback);
    // the superview is returned retained.
    unsafe { view.superview() }
}

thread_local! {
    /// Per web view label: the view it serves (by address) and its helper. Main thread only.
    static HELPERS: RefCell<HashMap<String, (usize, Retained<WKWebView>)>> = RefCell::new(HashMap::new());
}

/// A closed webview must release both its cached helper and any outstanding native job.
/// Taking the waiting cell makes late activity callbacks harmless. Keep the label reserved
/// until its timer is serviced, including when another view reuses the closed view's label.
pub(super) fn evict(label: &str) {
    let waiting = WAITING.with_borrow(|pending| pending.get(label).map(|(_, waiting)| waiting.clone()));
    if let Some((job, helper)) = waiting.and_then(|waiting| waiting.take()) {
        helper.removeFromSuperview();
        job.skip(Skip::NoView);
    }
    HELPERS.with_borrow_mut(|helpers| {
        evict_label(helpers, label, |(_, helper)| helper.removeFromSuperview());
    });
    RELEASED_OUTPUT.with_borrow_mut(|released| {
        evict_label(released, label, |_| {});
    });
}

/// The helper for `view`, made on first use (and again if the label now names another view).
fn helper_for(label: &str, view: &Retained<WKWebView>, mtm: MainThreadMarker) -> Option<Retained<WKWebView>> {
    let owner = Retained::as_ptr(view) as usize;
    HELPERS.with_borrow_mut(|helpers| {
        if let Some((served, helper)) = helpers.get(label) {
            if *served == owner {
                return Some(helper.clone());
            }
            helper.removeFromSuperview();
            helpers.remove(label);
        }
        let helper = make_helper(view, mtm)?;
        helpers.insert(label.to_owned(), (owner, helper.clone()));
        Some(helper)
    })
}

/// A hidden 1×1 web view in `view`'s web content process (`_relatedWebView`). Its own empty
/// user content controller keeps Tauri's scripts and IPC handlers out of it, and its empty
/// document runs no script. It exists only to enter a window before each release.
fn make_helper(view: &WKWebView, mtm: MainThreadMarker) -> Option<Retained<WKWebView>> {
    // SAFETY: on the main thread; `configuration` returns a copy, every SPI selector is
    // checked with respondsToSelector: (or the class looked up) first, and the argument and
    // return types match the methods' declarations.
    unsafe {
        let configuration = view.configuration();
        if !responds(&configuration, sel!(_setRelatedWebView:)) || !responds(&configuration, sel!(setUserContentController:)) {
            return None;
        }
        let controller: Option<Retained<AnyObject>> = msg_send![AnyClass::get(c"WKUserContentController")?, new];
        let controller = controller?;
        let _: () = msg_send![&*configuration, _setRelatedWebView: view];
        let _: () = msg_send![&*configuration, setUserContentController: &*controller];
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let helper = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &configuration);
        if !responds(&helper, sel!(_doAfterActivityStateUpdate:)) {
            return None;
        }
        helper.setHidden(true);
        let _ = helper.loadHTMLString_baseURL(&NSString::from_str(""), None);
        Some(helper)
    }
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

/// Sends the release, distinguishing shutdown and missing SPI from a helper that did not re-arm it.
fn release_page(app: &tauri::AppHandle, view: &WKWebView, rearmed: bool, main_only: bool) -> Result<&'static str, Skip> {
    if super::app_shutting_down(app) {
        return Err(Skip::Shutdown);
    }
    let object: &AnyObject = view;
    // SAFETY: every selector is checked with respondsToSelector: first; all take no
    // arguments and return void or an object, matching the declared return types.
    unsafe {
        let suspend = responds(object, sel!(_processWillSuspendImminentlyForTesting)) && responds(object, sel!(_processDidResumeForTesting));
        let configuration = view.configuration();
        let pool: Option<Retained<AnyObject>> = msg_send![&*configuration, processPool];
        let gc_pool = pool.filter(|pool| responds(pool, sel!(_garbageCollectJavaScriptObjectsForTesting)));
        let shutting_down = super::app_shutting_down(app);
        // On screen, suspension would flash the window white (page_release_method).
        let visible = !view_occluded(view);
        let method = page_release_method(visible, shutting_down, rearmed, suspend, gc_pool.is_some(), main_only)?;
        // Queue collection before eviction and suspension so the latter can release pages
        // backing JavaScript objects that the shed just made unreachable.
        if let Some(pool) = gc_pool.filter(|_| pool_gc_allowed(shutting_down, main_only)) {
            let _: () = msg_send![&*pool, _garbageCollectJavaScriptObjectsForTesting];
        }
        if responds(object, sel!(_clearBackForwardCache)) {
            let _: () = msg_send![object, _clearBackForwardCache];
        }
        match method {
            ReleaseMethod::Suspend => {
                // Never one without the other: suspension freezes the layer trees until resume.
                let _: () = msg_send![object, _processWillSuspendImminentlyForTesting];
                let _: () = msg_send![object, _processDidResumeForTesting];
                Ok("suspend")
            }
            ReleaseMethod::Gc => Ok("gc"),
        }
    }
}
