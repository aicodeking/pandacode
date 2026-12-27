//! The native update question (`page_fallback`) and its answer, which the page's own updater obeys.

use super::InstallOutcome;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The question is on screen. The page can become ready behind it, and its updater waits for the answer.
static ASKING: AtomicBool = AtomicBool::new(false);

/// The version refused with Not now, for this run.
static REFUSED: Mutex<Option<String>> = Mutex::new(None);

pub(super) fn asking() -> bool {
    ASKING.load(Ordering::SeqCst)
}

pub(super) fn question_opens() {
    ASKING.store(true, Ordering::SeqCst);
}

/// Keeps a refusal before the question closes, so the page never sees neither.
pub(super) fn question_answered(version: &str, install: bool) {
    if !install {
        *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(version.to_owned());
    }
    ASKING.store(false, Ordering::SeqCst);
}

/// Whether the page must keep its download: the question is open, or this would install by itself
/// the version the user refused, or an older one.
pub(super) fn held_back(version: &str, automatic: bool) -> Option<InstallOutcome> {
    if asking() {
        return Some(InstallOutcome::Busy { reason: "Answer the open update dialog to continue." });
    }
    // Releases are X.Y.Z.
    let numbers = |version: &str| version.split('.').map_while(|part| part.parse().ok()).collect::<Vec<u64>>();
    (automatic && REFUSED.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .is_some_and(|refused| numbers(version) <= numbers(refused))).then_some(InstallOutcome::Held)
}
