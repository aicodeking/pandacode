//! When the UI is done changing after an act: an AXObserver on the target app (made once per
//! app and kept, armed before the batch runs) whose run loop source lives on one long-lived
//! background thread (`observer_loop`), which runs its CFRunLoop continuously and records each
//! Accessibility notification as it arrives (`Times::record`). The settle waits until no
//! notification has come for `QUIET` (at most `CAP`). Async UI (a web page loading, a list
//! filling in) keeps sending notifications, which a fingerprint of a few attributes can miss.
//! An app that never goes quiet (a spinner, a clock) is let go once its fingerprint holds
//! still across `QUIET` after `BURST`. Where no observer can be made (the app is hung or does
//! not send notifications), `act::settle` polls a fingerprint.
use objc2_application_services::{AXError, AXObserver, AXUIElement};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFRunLoopRunResult, CFRunLoopSource, CFString};
use std::{
    cell::Cell,
    ffi::c_void,
    mem::ManuallyDrop,
    ptr::NonNull,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak},
    thread::sleep,
    time::{Duration, Instant},
};

use super::ax::Element;

mod cache;
mod quiet;
use cache::{start_time, Cache, Found};
pub use quiet::CAP;
use quiet::{early_for, poll_until, quiet_with, time_left, Clock, FOCUS_SILENT};

/// What counts as the UI changing. Registered on the application element, which delivers
/// them for every element of the app.
const NOTIFICATIONS: [&str; 12] = [
    "AXValueChanged",
    "AXUIElementDestroyed",
    "AXCreated",
    FOCUS_CHANGED,
    "AXFocusedWindowChanged",
    "AXLayoutChanged",
    "AXTitleChanged",
    "AXSelectedChildrenChanged",
    "AXSelectedTextChanged",
    "AXRowCountChanged",
    "AXWindowCreated",
    "AXMenuOpened",
];
const FOCUS_CHANGED: &str = "AXFocusedUIElementChanged";
const VALUE_CHANGED: &str = "AXValueChanged";
/// The observer thread's private run loop mode: only the observers' sources run in it.
const MODE: &str = "PandaCodeComputerSettle";

/// Distinct notified elements kept per batch (`notified`).
pub const KEPT_NOTIFIED: usize = 8;
/// Elements kept per notification list.
const KEPT_CHANGES: usize = 16;

/// What a notification means to the waits.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Focus,
    Value,
    Other,
}

/// What the observer thread recorded for one app, bounded: counters, and lists capped at
/// `KEPT_NOTIFIED` / `KEPT_CHANGES`. Generic over the element so the recording is testable.
struct Times<E = Element> {
    /// When the latest notification came (or the last `mark`).
    last: Instant,
    /// Notifications recorded so far.
    count: u64,
    /// `count` at the last `mark`: a wait heard something when it moved past it.
    marked: u64,
    /// The latest focus change since the last `mark`.
    focus: Option<Instant>,
    /// Elements whose AXValueChanged came since the last `mark` (at most `KEPT_CHANGES`).
    values: Vec<E>,
    /// Notifications since the last `arm`; None before one (an observer made by the settle
    /// itself saw nothing of the batch).
    since_arm: Option<usize>,
    /// The distinct elements notified since the last `arm`. None is the overflow flag: past
    /// `KEPT_NOTIFIED` (too many to re-read one by one), so a merged read is refused.
    notified: Option<Vec<E>>,
    /// When the last `arm` was (the batch's start).
    armed: Option<Instant>,
}

impl<E: PartialEq> Times<E> {
    fn new(now: Instant) -> Self {
        Times { last: now, count: 0, marked: 0, focus: None, values: Vec::new(), since_arm: None, notified: None, armed: None }
    }
    /// One notification of `kind` from the element `element()` makes (called only when kept).
    fn record(&mut self, now: Instant, kind: Kind, element: impl Fn() -> E) {
        self.last = now;
        self.count += 1;
        if let Some(count) = self.since_arm.as_mut() {
            *count += 1;
        }
        note_notified(&mut self.notified, &element);
        match kind {
            Kind::Focus => self.focus = Some(now),
            Kind::Value if self.values.len() < KEPT_CHANGES => self.values.push(element()),
            _ => {}
        }
    }
    /// Between actions: the quiet window and the focus and value waits start from `now`;
    /// with `arm`, so do the batch's counts.
    fn mark(&mut self, now: Instant, arm: bool) {
        self.last = now;
        self.marked = self.count;
        self.focus = None;
        self.values.clear();
        if arm {
            self.since_arm = Some(0);
            self.notified = Some(Vec::new());
            self.armed = Some(now);
        }
    }
}

/// An app's recorded notifications and the wake for the waits on them.
struct Shared {
    times: Mutex<Times>,
    heard: Condvar,
}

impl Shared {
    fn times(&self) -> MutexGuard<'_, Times> {
        self.times.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// Blocks until a notification past `seen` (a count) is recorded or `slice` passes; the
    /// count then.
    fn wait_past(&self, seen: u64, slice: Duration) -> u64 {
        let times = self.times();
        let (times, _) = self.heard.wait_timeout_while(times, slice, |t| t.count == seen).unwrap_or_else(|p| p.into_inner());
        times.count
    }
}

/// One app's observer, registered once and kept (`Cache`); its source is on the observer
/// thread's run loop from `make` until it is dropped.
struct Watch {
    _observer: CFRetained<AXObserver>,
    source: CFRetained<CFRunLoopSource>,
    /// Every notification was registered.
    whole: bool,
    shared: Arc<Shared>,
}
// SAFETY: the observer and its source are CF objects with thread-safe retain/release; the
// source is added in `make` and invalidated in `drop` (both thread-safe CF calls), and the
// callback, on the observer thread, touches only `Shared`.
unsafe impl Send for Watch {}
unsafe impl Sync for Watch {}

impl Watch {
    fn times(&self) -> MutexGuard<'_, Times> {
        self.shared.times()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Off every run loop: no more callbacks start (one in flight holds its own `Arc`).
        self.source.invalidate();
    }
}

/// The observer thread's run loop: started on first use, runs for the life of the process.
struct Loop {
    run_loop: CFRetained<CFRunLoop>,
    thread: std::thread::Thread,
}
// SAFETY: only CFRunLoopAddSource and CFRunLoopWakeUp are called on it from other threads,
// both thread-safe.
unsafe impl Send for Loop {}
unsafe impl Sync for Loop {}

/// The observer thread (`Loop`), made once; None when it could not start.
fn observer_loop() -> Option<&'static Loop> {
    static LOOP: OnceLock<Option<Loop>> = OnceLock::new();
    LOOP.get_or_init(|| {
        let (sent, got) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("computer-ax-observers".into()).spawn(move || {
            let Some(run_loop) = CFRunLoop::current() else { return };
            if sent.send(Loop { run_loop, thread: std::thread::current() }).is_err() {
                return;
            }
            let mode = CFString::from_static_str(MODE);
            loop {
                // With no source in the mode the run returns at once: sleep until `make` adds one
                // (or `wake`), waking every `seen::IDLE / 2` while remembered trees are kept.
                // Otherwise it returns every `IDLE` to let idle observers go (`Cache::sweep`):
                // an app the agent left stops notifying within twice `IDLE`.
                if CFRunLoop::run_in_mode(Some(&mode), cache::IDLE.as_secs_f64(), false) == CFRunLoopRunResult::Finished {
                    if super::seen::sweep_idle(Instant::now()) {
                        std::thread::park_timeout(super::seen::IDLE / 2);
                    } else {
                        std::thread::park();
                    }
                } else {
                    // Taken out under the lock, dropped (their sources invalidated) outside it.
                    let idle = cache().sweep(Instant::now());
                    drop(idle);
                    super::seen::sweep_idle(Instant::now());
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("Computer use: no observer thread: {error}");
            return None;
        }
        got.recv().ok()
    })
    .as_ref()
}

/// Wakes the observer thread from an indefinite park so it sweeps `seen` again.
pub(super) fn wake() {
    if let Some(observers) = observer_loop() {
        observers.thread.unpark();
    }
}

thread_local! {
    /// The names `noticed` tells apart, made once on the observer thread (no allocation per
    /// notification).
    static NAMES: (CFRetained<CFString>, CFRetained<CFString>) = (CFString::from_static_str(FOCUS_CHANGED), CFString::from_static_str(VALUE_CHANGED));
}

/// Called on the observer thread for each notification.
unsafe extern "C-unwind" fn noticed(_: NonNull<AXObserver>, element: NonNull<AXUIElement>, name: NonNull<CFString>, refcon: *mut c_void) {
    // SAFETY: `refcon` is a `Weak<Shared>` from `make` that is never released, so the pointer
    // stays valid; ManuallyDrop keeps this call from releasing it.
    let weak = ManuallyDrop::new(unsafe { Weak::from_raw(refcon as *const Shared) });
    let Some(shared) = weak.upgrade() else { return };
    // SAFETY: the name is a valid CFString for the call.
    let name = unsafe { name.as_ref() };
    let kind = NAMES.with(|(focus, value)| if name == &**focus { Kind::Focus } else if name == &**value { Kind::Value } else { Kind::Other });
    // SAFETY: the element is valid for the call; retained, it outlives it.
    shared.times().record(Instant::now(), kind, || Element(unsafe { CFRetained::retain(element) }));
    shared.heard.notify_all();
}

/// An observer on `pid` with every notification registered it could: the watch and whether
/// all of them were (a hung app's is partial, and made again by the next `arm`). None when
/// none could be registered.
fn make(pid: i32) -> Option<(Watch, bool)> {
    let observers = observer_loop()?;
    let mut out: *mut AXObserver = std::ptr::null_mut();
    // SAFETY: `out` receives a +1 reference on success.
    let created = unsafe { AXObserver::create(pid, Some(noticed), NonNull::from(&mut out)) };
    let raw = NonNull::new(out).filter(|_| created == AXError::Success)?;
    // SAFETY: a Create function returned a +1 reference.
    let observer: CFRetained<AXObserver> = unsafe { CFRetained::from_raw(raw) };
    let shared = Arc::new(Shared { times: Mutex::new(Times::new(Instant::now())), heard: Condvar::new() });
    // ponytail: the callback's Weak is never released (a callback may still be running when
    // the Watch goes), so each observer made leaks one small allocation (its `Shared`'s
    // ArcInner, its contents dropped); observers are made a few times a minute at most.
    let refcon = Weak::into_raw(Arc::downgrade(&shared)) as *mut c_void;
    let app = Element::application(pid).quick();
    let (mut added, mut whole) = (0, true);
    for name in NOTIFICATIONS {
        // SAFETY: `refcon` stays valid for good (see above).
        match unsafe { observer.add_notification(&app.0, &CFString::from_static_str(name), refcon) } {
            AXError::Success | AXError::NotificationAlreadyRegistered => added += 1,
            AXError::NotificationUnsupported => {}
            // A hung app: every further call would wait out its timeout too.
            AXError::CannotComplete => {
                whole = false;
                break;
            }
            _ => whole = false,
        }
    }
    if added == 0 {
        // SAFETY: nothing was registered and the source is on no run loop: no callback can
        // hold the Weak, so it is released here.
        drop(unsafe { Weak::from_raw(refcon as *const Shared) });
        return None;
    }
    // SAFETY: the observer is alive and kept with its source.
    let source = unsafe { observer.run_loop_source() };
    observers.run_loop.add_source(Some(&source), Some(&CFString::from_static_str(MODE)));
    observers.thread.unpark();
    observers.run_loop.wake_up();
    Some((Watch { _observer: observer, source, shared, whole }, whole))
}

/// The process's start time (µs), which tells a pid's process from a later one with the
/// same pid. None once it has exited.
fn started(pid: i32) -> Option<u64> {
    // SAFETY: a plain struct the call fills in; the size passed is its size.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let filled = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut c_void, size) };
    (filled == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// Kept observers, reused across a run's actions; idle ones are let go by the observer
/// thread's sweep, all of them by `release_all`.
static WATCHES: Mutex<Cache<Watch>> = Mutex::new(Cache::new());

fn cache() -> std::sync::MutexGuard<'static, Cache<Watch>> {
    WATCHES.lock().unwrap_or_else(|p| p.into_inner())
}

/// The start time `started` last read, per pid, and when: reused for `START_KEPT` so a batch
/// (one `arm`, a `reset` per action, the settle) pays the syscall once. `arm` reads it again.
static STARTS: Mutex<Option<(i32, Option<u64>, Instant)>> = Mutex::new(None);

/// `pid`'s observer, made (outside the lock: a hung app may take a while) when none is kept
/// and `may_make`; with whether it was made just now.
fn watch(pid: i32, renew: bool, may_make: bool) -> Option<(Arc<Watch>, bool)> {
    let started = start_time(&mut STARTS.lock().unwrap_or_else(|p| p.into_inner()), pid, Instant::now(), renew, || started(pid));
    // Bound first: a guard in the match head would be held into `keep` below.
    let found = cache().find(Instant::now(), pid, started, renew);
    match found {
        Found::Kept(watch) => Some((watch, false)),
        Found::Failed => None,
        Found::Make if !may_make => None,
        Found::Make => {
            let made = make(pid);
            cache().keep(Instant::now(), pid, started?, made).map(|watch| (watch, true))
        }
    }
}

/// Lets go of every kept observer (computer use was stopped or turned off): their apps stop
/// notifying the observer thread.
pub fn release_all() {
    let all = cache().take_all();
    drop(all);
}

/// Before a batch: makes (or reuses) the observer on `pid`, so its notifications count from
/// the first action on, and the settle after it pays no registration. Not for this process
/// (never a target; its main thread would have to answer the registration).
pub fn arm(pid: i32) {
    if pid as u32 != std::process::id() {
        mark(pid, true);
    }
}

/// Notifications `pid` sent since `arm`: None when unknown, because no observer was armed for
/// the batch or not every notification was registered.
pub fn since_arm(pid: i32) -> Option<usize> {
    let (watch, _) = watch(pid, false, false)?;
    let count = watch.times().since_arm;
    count.filter(|_| watch.whole)
}

/// Adds a notified element to `list` (`Times::notified`) unless it is there; past
/// `KEPT_NOTIFIED` distinct ones the list gives up (None: overflowed).
fn note_notified<E: PartialEq>(list: &mut Option<Vec<E>>, element: impl FnOnce() -> E) {
    let Some(kept) = list.as_mut() else { return };
    let element = element();
    if kept.contains(&element) {
        return;
    }
    if kept.len() >= KEPT_NOTIFIED {
        *list = None;
    } else {
        kept.push(element);
    }
}

/// The distinct elements `pid` notified since `arm`. None when unknown (no observer armed for
/// the batch, or not every notification registered) or overflowed (more than `KEPT_NOTIFIED`).
pub fn notified(pid: i32) -> Option<Vec<Element>> {
    let (watch, _) = watch(pid, false, false)?;
    let notified = watch.times().notified.clone();
    notified.filter(|_| watch.whole)
}

/// When `pid`'s observer was last armed (the batch's start), if one is kept.
pub fn armed_at(pid: i32) -> Option<Instant> {
    let (watch, _) = watch(pid, false, false)?;
    let armed = watch.times().armed;
    armed
}

/// Between actions and before a key that may move focus: starts the quiet window and the
/// focus wait from now. No-op without a kept observer (unless `may_make`).
fn mark(pid: i32, may_make: bool) {
    if let Some((watch, _)) = watch(pid, may_make, may_make) {
        watch.times().mark(Instant::now(), may_make);
    }
}

/// `mark` for a kept observer only.
pub fn reset(pid: i32) {
    mark(pid, false);
}

/// After a key that may move focus (Tab, Return), sent after a `reset`: waits for the app's
/// AXFocusedUIElementChanged, at most `cap` or until `cancelled()`. Without an observer, the
/// whole `cap`. True when the focus change came.
/// With `silent`, it ends after `FOCUS_SILENT` when no notification of any kind came since the
/// `reset` (the key or focus moved nothing); without it (the quiet period after a focus
/// change) it runs on.
pub fn await_focus(pid: i32, cap: Duration, silent: bool, cancelled: &dyn Fn() -> bool) -> bool {
    await_until(pid, cap, silent.then_some(FOCUS_SILENT), cancelled, &|times| times.focus.is_some(), &|| false)
}

/// After ⌘V sent after a `reset`: waits until `target`'s AXValueChanged or `changed()` (asked
/// every `SLICE`: the field's text or selection moved), so the app took the paste and read
/// the clipboard; at most `cap`. The whole `cap` without a target, or when neither comes.
/// True when one came.
pub fn await_value(pid: i32, target: Option<&Element>, cap: Duration, changed: &dyn Fn() -> bool) -> bool {
    match target {
        Some(target) => await_until(pid, cap, None, &|| false, &|times| times.values.contains(target), changed),
        None => {
            sleep(cap);
            false
        }
    }
}

/// Blocks on the kept observer's records until `done` (true) or `poll()` (asked every
/// `SLICE`), `cap` passes, `silent` passes with no notification at all since the last `mark`,
/// or `cancelled()`; a notification wakes it at once. Without an observer only `poll` is
/// asked, for the whole `cap`.
fn await_until(pid: i32, cap: Duration, silent: Option<Duration>, cancelled: &dyn Fn() -> bool, done: &dyn Fn(&Times) -> bool, poll: &dyn Fn() -> bool) -> bool {
    let start = Instant::now();
    let left = || cap.saturating_sub(start.elapsed());
    let waited = watch(pid, false, false).map(|(watch, _)| {
        let (marked, seen) = {
            let times = watch.times();
            (times.marked, Cell::new(times.count))
        };
        let left = || time_left(start.elapsed(), cap, silent, watch.times().count != marked);
        poll_until(&|| done(&watch.times()) || poll(), &left, cancelled, |slice| seen.set(watch.shared.wait_past(seen.get(), slice)))
    });
    waited.unwrap_or_else(|| poll_until(poll, &left, cancelled, sleep))
}

/// Waits until `pid`'s UI sends no notification for `QUIET` (at most `CAP`, or until
/// `cancelled()`, or a burst's fingerprint holds still: `unchanged` takes a fingerprint and
/// says whether it equals the one it took before). Uses the observer `arm` made, or makes
/// one. False when there is none: the caller polls instead. `sync_ax`: the batch was
/// synchronous Accessibility actions only, in an app that is no web engine (`early_for`).
pub fn wait_quiet(pid: i32, sync_ax: bool, cancelled: &dyn Fn() -> bool, unchanged: &mut dyn FnMut() -> bool) -> bool {
    let start = Instant::now();
    let Some((watch, made)) = watch(pid, false, true) else { return false };
    if made {
        // The quiet window starts once the observer listens: registering a slow app may
        // take longer than the window itself.
        watch.times().last = Instant::now();
    }
    if start.elapsed() >= CAP {
        return false;
    }
    // Heard: anything recorded since the last `mark` (the last action's start).
    let marked = watch.times().marked;
    // Only an observer armed before the batch saw everything since the act: one made now
    // may have missed it, so it waits the full quiet window.
    let early = (!made).then(|| early_for(sync_ax));
    let clock = Clock { now: &|| start.elapsed(), last: &|| watch.times().last.saturating_duration_since(start), heard: &|| watch.times().count != marked };
    // The observer thread records meanwhile: the wait only sleeps between looks.
    quiet_with(&clock, sleep, early, cancelled, unchanged);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notified_elements_are_kept_once_up_to_the_cap() {
        let mut list = Some(Vec::new());
        for element in [1, 2, 1, 3] {
            note_notified(&mut list, || element);
        }
        assert_eq!(list, Some(vec![1, 2, 3]), "each element once");
        let mut never = None::<Vec<u8>>;
        note_notified(&mut never, || panic!("not armed: nothing is retained"));
        for element in 0..=KEPT_NOTIFIED as u8 {
            note_notified(&mut list, || element + 10);
        }
        assert_eq!(list, None, "too many: unknown, so the caller reads everything");
    }

    /// The observer thread's recording, with injected notifications: counted whether or not a
    /// wait runs (no backlog heuristic), bounded, and flagged when the notified list overflows.
    #[test]
    fn notifications_are_recorded_as_they_arrive_and_overflow_is_flagged() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut times = Times::<u32>::new(t0);
        times.record(at(1), Kind::Other, || 9);
        assert_eq!((times.count, times.since_arm, times.notified.clone()), (1, None, None), "before an arm: counted, no batch list");
        times.mark(at(2), true);
        // A typed word: one element notifies many times, more than the old port backlog (4).
        for ms in 3..20 {
            times.record(at(ms), if ms == 5 { Kind::Focus } else { Kind::Value }, || 4);
        }
        times.record(at(20), Kind::Other, || 5);
        assert_eq!((times.since_arm, times.notified.clone()), (Some(18), Some(vec![4, 5])), "a busy batch still merges");
        assert_eq!((times.last, times.focus, times.count - times.marked), (at(20), Some(at(5)), 18));
        assert_eq!(times.values.len(), KEPT_CHANGES, "value list bounded");
        times.mark(at(21), false);
        assert_eq!((times.focus, times.values.len(), times.since_arm, times.count - times.marked), (None, 0, Some(18), 0), "a reset keeps the batch's counts");
        for key in 0..=KEPT_NOTIFIED as u32 {
            times.record(at(22), Kind::Other, || 100 + key);
        }
        assert_eq!(times.notified, None, "overflowed: the merged read is refused");
        times.mark(at(30), true);
        assert_eq!((times.since_arm, times.notified.clone()), (Some(0), Some(vec![])), "the next arm starts clean");
    }

    /// A wait blocked on the records wakes when one comes, not at the end of its slice.
    #[test]
    fn a_recorded_notification_wakes_a_blocked_wait() {
        let shared = Arc::new(Shared { times: Mutex::new(Times::new(Instant::now())), heard: Condvar::new() });
        let (ready, go) = std::sync::mpsc::channel::<()>();
        let notifier = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                go.recv().unwrap();
                shared.times().count += 1;
                shared.heard.notify_all();
            })
        };
        let seen = shared.times().count;
        ready.send(()).unwrap();
        assert_eq!(shared.wait_past(seen, Duration::from_secs(30)), seen + 1);
        notifier.join().unwrap();
        assert_eq!(shared.wait_past(seen, Duration::from_secs(30)), seen + 1, "already past: returns at once");
    }

    /// The real arm/reset/focus path on one pid never blocks on its own cache lock (a guard
    /// once held from `find` into `keep` hung it). The app is a child process of ours, so its
    /// start time reads and the make-then-keep path runs.
    #[test]
    fn arming_twice_and_resetting_the_same_app_does_not_deadlock() {
        let mut child = std::process::Command::new("/bin/sleep").arg("10").spawn().unwrap();
        let pid = child.id() as i32;
        assert!(started(pid).is_some());
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            arm(pid);
            arm(pid);
            reset(pid);
            await_focus(pid, Duration::from_millis(10), true, &|| false);
            let app = Element::application(pid);
            assert!(!await_value(pid, Some(&app), Duration::from_millis(10), &|| false), "no value change came");
            assert!(await_value(pid, Some(&app), Duration::from_secs(5), &|| true), "a polled change ends the hold at once");
            let _ = since_arm(pid);
            let _ = done.send(());
        });
        let finished = wait.recv_timeout(Duration::from_secs(10)).is_ok();
        let _ = child.kill();
        let _ = child.wait();
        assert!(finished, "arm, arm, reset and await_focus finish");
    }

    /// An observer on this process can be made and the wait stays bounded.
    #[test]
    fn the_real_wait_is_bounded() {
        let started = Instant::now();
        wait_quiet(std::process::id() as i32, false, &|| false, &mut || false);
        assert!(started.elapsed() < CAP + Duration::from_millis(1500), "{:?}", started.elapsed());
    }
}
