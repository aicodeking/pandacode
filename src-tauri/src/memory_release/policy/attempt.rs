//! Release attempt gating, scope narrowing, SPI method selection and native helper bookkeeping.

use super::{Foreground, TYPING_WITHIN};
use std::collections::{hash_map::Entry, HashMap};
use std::time::Duration;

/// Why a release did not run; transient skips use the bounded retry policy.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::memory_release) enum Skip {
    /// The app is shutting down: abort without touching WebKit or retrying.
    Shutdown,
    /// The web view is occluded and either main-only (cannot re-arm suspension or pool-GC) or
    /// already released since the latest output.
    Occluded,
    /// A key went down (HID) or the page saw trusted input within `TYPING_WITHIN`.
    Typing,
    /// A mouse button went down or the wheel scrolled within `TYPING_WITHIN`.
    Pointer,
    /// Output resumed, something on screen switched or painted, or the background view's state is unknown.
    Visible,
    /// A page plays sound.
    Audible,
    /// A helper operation or its timeout is still outstanding for this web view label.
    HelperBusy,
    /// Suspension could not run and no GC fallback is available within scope; retry later.
    HelperTimeout,
    /// None of the release SPI is present; stop attempting native releases for this watcher.
    NoSpi,
    /// No web view to release, or it is gone.
    NoView,
    /// Tauri could not reach the web view.
    Webview,
    /// The main thread did not get to it within `MAIN_WAIT`: withdrawn.
    Expired,
}

/// What one web view's release did.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::memory_release) enum Outcome {
    /// The suspension (or, without it, the JavaScript GC) was sent. `rearmed`: the helper entered
    /// the window first, so WebKit's release on suspension is armed.
    Ran { method: &'static str, rearmed: bool },
    /// Only the pool-wide JavaScript GC ran, because the view was occluded: the helper cannot
    /// re-arm the suspension there. The suspension itself is still owed once the view is visible.
    RanGcOccluded,
    Skipped(Skip),
}

impl Outcome {
    pub(in crate::memory_release) fn ran(self) -> bool {
        matches!(self, Outcome::Ran { .. } | Outcome::RanGcOccluded)
    }
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outcome::Ran { method, rearmed } => write!(f, "ran({method}, rearmed={rearmed})"),
            Outcome::RanGcOccluded => write!(f, "ran(gc while occluded; suspension owed)"),
            Outcome::Skipped(skip) => write!(f, "skipped({skip:?})"),
        }
    }
}

/// Shutdown stops immediately; any real release wins; otherwise retry transient skips on visible
/// views before settling for occluded-without-output or declaring SPI unavailable.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn combine(outcomes: &[(String, Outcome)]) -> Outcome {
    outcomes
        .iter()
        .map(|(_, outcome)| *outcome)
        .find(|outcome| *outcome == Outcome::Skipped(Skip::Shutdown))
        .or_else(|| outcomes.iter().map(|(_, outcome)| *outcome).find(|outcome| outcome.ran()))
        .or_else(|| {
            outcomes
                .iter()
                .map(|(_, outcome)| *outcome)
                .find(|outcome| !matches!(outcome, Outcome::Skipped(Skip::Occluded | Skip::NoSpi)))
        })
        .or_else(|| outcomes.iter().map(|(_, outcome)| *outcome).find(|outcome| *outcome == Outcome::Skipped(Skip::Occluded)))
        .or_else(|| outcomes.first().map(|(_, outcome)| *outcome))
        .unwrap_or(Outcome::Skipped(Skip::NoView))
}

/// An occluded web view cannot complete a main-only release (the helper never updates on an
/// occluded window, and pool GC is disallowed), and never runs an all-views release when no output
/// arrived since its last completed release (or since launch, when both sequences are 0).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn view_can_release(occluded: bool, main_only: bool, current_output: u64, released_output: u64) -> Result<(), Skip> {
    if occluded && (main_only || current_output == released_output) {
        Err(Skip::Occluded)
    } else {
        Ok(())
    }
}

/// What holds a release off right now. Both paths stop on shutdown and wait for input and activity;
/// the background path also needs a report of what is on screen.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn hold_reason(
    shutting_down: bool,
    background: bool,
    foreground: Foreground,
    typing_idle: Duration,
    pointer_idle: Duration,
) -> Option<Skip> {
    if shutting_down {
        Some(Skip::Shutdown)
    } else if typing_idle < TYPING_WITHIN {
        Some(Skip::Typing)
    } else if pointer_idle < TYPING_WITHIN {
        Some(Skip::Pointer)
    } else if foreground == Foreground::Active || (background && foreground == Foreground::Unknown) {
        Some(Skip::Visible)
    } else {
        None
    }
}

/// Rechecks a release after the shed grace. Hidden output narrows an all-view release to the
/// main view; shutdown, unknown output or visible activity holds it off. Input gates apply to both scopes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn release_scope(
    shutting_down: bool,
    background: bool,
    streaming: Option<bool>,
    foreground: Foreground,
    typing_idle: Duration,
    pointer_idle: Duration,
) -> Result<bool, Skip> {
    if shutting_down {
        return Err(Skip::Shutdown);
    }
    let background = background || streaming == Some(true);
    let foreground = if streaming.is_none() { Foreground::Active } else { foreground };
    hold_reason(false, background, foreground, typing_idle, pointer_idle).map_or(Ok(background), Err)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::memory_release) enum ReleaseMethod {
    Suspend,
    Gc,
}

/// A process pool can contain sibling views, so GC requires an all-views release.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn pool_gc_allowed(shutting_down: bool, main_only: bool) -> bool {
    !shutting_down && !main_only
}

/// Suspension needs a re-armed helper; pool GC is permitted only for all-views releases.
/// Shutdown aborts before any SPI is sent; unusable SPI retries; no release SPI at all is permanent.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn release_method(
    shutting_down: bool,
    rearmed: bool,
    suspend: bool,
    gc: bool,
    main_only: bool,
) -> Result<ReleaseMethod, Skip> {
    if shutting_down {
        Err(Skip::Shutdown)
    } else if rearmed && suspend {
        Ok(ReleaseMethod::Suspend)
    } else if gc && pool_gc_allowed(shutting_down, main_only) {
        Ok(ReleaseMethod::Gc)
    } else if suspend || gc {
        Err(Skip::HelperTimeout)
    } else {
        Err(Skip::NoSpi)
    }
}

/// `release_method` for a page that may be on screen. Suspension discards the page's painted layers until
/// WebKit repaints, which shows as a white flash of the whole window, so a visible page never suspends: it takes
/// pool GC when the scope allows it and otherwise waits (`Skip::Visible`) until it is hidden or covered.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn page_release_method(
    visible: bool,
    shutting_down: bool,
    rearmed: bool,
    suspend: bool,
    gc: bool,
    main_only: bool,
) -> Result<ReleaseMethod, Skip> {
    if !visible {
        release_method(shutting_down, rearmed, suspend, gc, main_only)
    } else if shutting_down {
        Err(Skip::Shutdown)
    } else if gc && pool_gc_allowed(shutting_down, main_only) {
        Ok(ReleaseMethod::Gc)
    } else {
        Err(Skip::Visible)
    }
}

/// Runs one release attempt: aborts if shutdown is set before shedding or during `SHED_GRACE`,
/// then rechecks scope (`scope_now`) before dispatching to any web view.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn run_attempt(
    mut background: bool,
    shutting_down: impl Fn() -> bool,
    shed: impl FnOnce(),
    wait_grace: impl FnOnce(),
    recheck_scope: impl FnOnce(bool) -> Result<bool, Skip>,
    release_views: impl FnOnce(bool) -> Vec<(String, Outcome)>,
) -> (bool, Vec<(String, Outcome)>) {
    if shutting_down() {
        return (background, vec![("-".to_owned(), Outcome::Skipped(Skip::Shutdown))]);
    }
    shed();
    wait_grace();
    let outcomes = if shutting_down() {
        vec![("-".to_owned(), Outcome::Skipped(Skip::Shutdown))]
    } else {
        match recheck_scope(background) {
            Err(skip) => vec![("-".to_owned(), Outcome::Skipped(skip))],
            Ok(scope) => {
                background = scope;
                release_views(background)
            }
        }
    };
    (background, outcomes)
}

/// Removes a closed view's cached native state, disposing it on the owning thread.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn evict_label<T>(cache: &mut HashMap<String, T>, label: &str, dispose: impl FnOnce(T)) {
    if let Some(value) = cache.remove(label) {
        dispose(value);
    }
}

/// Reserve a label before attaching a helper or spawning its timer. A completed callback
/// keeps its slot until the timer is serviced, so retries cannot accumulate timeout threads.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn reserve_helper<T>(pending: &mut HashMap<String, T>, label: &str, waiting: T) -> bool {
    match pending.entry(label.to_owned()) {
        Entry::Vacant(slot) => {
            slot.insert(waiting);
            true
        }
        Entry::Occupied(_) => false,
    }
}
