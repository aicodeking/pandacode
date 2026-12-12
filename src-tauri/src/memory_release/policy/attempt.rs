//! Release attempt gating, scope narrowing and SPI method selection.

use super::{Foreground, TYPING_WITHIN};
use std::time::Duration;

/// Why a release did not run; transient skips use the bounded retry policy.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::memory_release) enum Skip {
    /// The app is shutting down: abort without touching WebKit or retrying.
    Shutdown,
    /// The web view is occluded and was already released since the latest output.
    Occluded,
    /// A key went down (HID) or the page saw trusted input within `TYPING_WITHIN`.
    Typing,
    /// A mouse button went down or the wheel scrolled within `TYPING_WITHIN`.
    Pointer,
    /// Output resumed, something on screen switched or painted, or the background view's state is unknown.
    Visible,
    /// A page plays sound.
    Audible,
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
    /// The release ran: the page shed, the cache drop and, if `PoolGc`, the JavaScript GC.
    Ran(ReleaseMethod),
    Skipped(Skip),
}

impl Outcome {
    pub(in crate::memory_release) fn ran(self) -> bool {
        matches!(self, Outcome::Ran(_))
    }
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outcome::Ran(method) => write!(f, "ran({method:?})"),
            Outcome::Skipped(skip) => write!(f, "skipped({skip:?})"),
        }
    }
}

/// Shutdown stops immediately; any real release wins; otherwise retry transient skips on visible
/// views before settling for occluded-without-output.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn combine(outcomes: &[(String, Outcome)]) -> Outcome {
    let find = |wanted: fn(&Outcome) -> bool| outcomes.iter().map(|(_, outcome)| *outcome).find(wanted);
    find(|outcome| *outcome == Outcome::Skipped(Skip::Shutdown))
        .or_else(|| find(|outcome| outcome.ran()))
        .or_else(|| find(|outcome| *outcome != Outcome::Skipped(Skip::Occluded)))
        .or_else(|| find(|_| true))
        .unwrap_or(Outcome::Skipped(Skip::NoView))
}

/// An occluded web view never releases again when no output arrived since its last completed
/// release (or since launch, when both sequences are 0). With new output it releases in either
/// scope: nothing a release sends changes what the window shows.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn view_can_release(occluded: bool, current_output: u64, released_output: u64) -> Result<(), Skip> {
    if occluded && current_output == released_output {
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
    /// Pool-wide JavaScript GC, then the cache drop.
    PoolGc,
    /// The cache drop only: a main-only release, or WebKit without the GC SPI. The page shed and
    /// the native cleanup that follow make it a complete release either way.
    CacheOnly,
}

/// A process pool can contain sibling views, so GC requires an all-views release.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn pool_gc_allowed(shutting_down: bool, main_only: bool) -> bool {
    !shutting_down && !main_only
}

/// Shutdown aborts before any SPI is sent; pool GC runs only for all-views releases where WebKit
/// has it; everything else is a cache-only release, which completes rather than retrying.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(in crate::memory_release) fn release_method(shutting_down: bool, gc: bool, main_only: bool) -> Result<ReleaseMethod, Skip> {
    if shutting_down {
        Err(Skip::Shutdown)
    } else if gc && pool_gc_allowed(shutting_down, main_only) {
        Ok(ReleaseMethod::PoolGc)
    } else {
        Ok(ReleaseMethod::CacheOnly)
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
