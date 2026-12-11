//! Waking Chromium and Electron trees (built only when asked, once per process) and what each
//! process is known to show: whether it took the wake, and whether a read found a web area.
use objc2_application_services::AXError;
use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use super::apps::App;
use super::ax::{Element, Limits};
use crate::computer::tree::Node;

/// After waking a Chromium or Electron tree (once per process), how long to wait for it to
/// grow: Electron apps take about a second to build it.
pub(super) const WAKE_WAIT: Duration = Duration::from_millis(1500);

/// The most elements `tree_size` counts.
pub(super) const TREE_CAP: usize = 300;
pub(super) const GROW_POLL: Duration = Duration::from_millis(50);

/// Elements in the first few hundred of `window`'s tree, quickly.
pub(super) fn tree_size(window: &Element) -> usize {
    let (never, keep) = (|| false, |_: i32| false);
    let mut limits = Limits { nodes: TREE_CAP, deadline: Instant::now() + Duration::from_millis(100), cancelled: &never, cut: false, truncated: false, skip: &keep, window: None, outside: 0, skipped: false, unknown_page: false };
    window.read((0.0, 0.0), 0, &mut limits);
    TREE_CAP - limits.nodes
}

/// A tree that was just woken fills in over the next moments: wait (at most `WAKE_WAIT`)
/// until it grows, so the first read, which later diffs compare against, is not a stub.
pub(super) fn await_web_tree(window: &Element) {
    wait_for_growth(|| tree_size(window), Instant::now() + WAKE_WAIT, std::thread::sleep);
}

/// Counts with `size` every `GROW_POLL` (`sleep`) until the count grows past the first one or
/// `deadline` passes. A first count at `TREE_CAP` returns at once: a tree that big is no stub,
/// and could never be seen to grow.
pub(super) fn wait_for_growth(mut size: impl FnMut() -> usize, deadline: Instant, mut sleep: impl FnMut(Duration)) {
    let before = size();
    if before >= TREE_CAP {
        return;
    }
    while Instant::now() < deadline {
        sleep(GROW_POLL.min(deadline.saturating_duration_since(Instant::now())));
        if size() > before {
            return;
        }
    }
}

/// Processes already asked for their full tree → whether they took it (Electron, Chromium).
pub(super) static WOKEN: Mutex<Option<HashMap<i32, bool>>> = Mutex::new(None);
/// Processes a read found a web area in.
pub(super) static SHOWS_WEB: LazyLock<Mutex<HashSet<i32>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
/// Processes kept in `WOKEN` and `SHOWS_WEB` before they are emptied.
pub(super) const MAX_PIDS: usize = 4096;

/// Electron and Chromium build their accessibility tree only when asked: once per process.
/// True when this call asked, the app took it and is a web engine (`grows_after_wake`: its
/// tree is filling in now); false when it was asked before, already had the tree on, or is
/// a Cocoa app that answered success but builds nothing more (no wait for it to grow). Its calls use the
/// 0.25 s timeout and count against the caller's deadline (`late`): past it, nothing is asked
/// and the next read asks again.
pub(super) fn wake_web_tree(app: &App, late: &dyn Fn() -> bool) -> bool {
    if took_wake(app.pid).is_some() || late() {
        return false;
    }
    // Chromium browsers also need AXEnhancedUserInterface for a full tree (`policy::BROWSERS`).
    let chromium = crate::computer::policy::browser_engine(&app.bundle_id) == Some(crate::computer::policy::Engine::Chromium);
    // Its own element: the quick timeout must not stay on the caller's.
    let root = Element::application(app.pid).quick();
    match wake_steps(chromium, |name| root.string(name) == "true", |name| root.try_set_bool(name, true), late) {
        Wake::AlreadyOn => {
            note_wake(app.pid, true);
            false
        }
        Wake::Asked(result) => {
            if wake_settled(result) {
                note_wake(app.pid, result == AXError::Success);
            }
            // Asked once per process: the bundle is looked up only after a success.
            result == AXError::Success && {
                let frameworks = if chromium { None } else { bundle_frameworks(app.pid) };
                grows_after_wake(chromium, |framework| frameworks.as_ref().is_none_or(|dir| dir.join(framework).exists()))
            }
        }
    }
}

/// The frameworks that build a web tree only when woken: Electron and CEF apps carry one.
const WEB_FRAMEWORKS: [&str; 2] = ["Electron Framework.framework", "Chromium Embedded Framework.framework"];

/// Whether an app that took the wake grows its tree after it, so the first read waits
/// (`await_web_tree`): a Chromium browser, or an app shipping a web framework (`has`; an
/// unreadable bundle counts as having it, which only costs the wait).
pub(super) fn grows_after_wake(chromium: bool, has: impl Fn(&str) -> bool) -> bool {
    chromium || WEB_FRAMEWORKS.iter().any(|framework| has(framework))
}

/// `Contents/Frameworks` of process `pid`'s app bundle, if it can be found.
fn bundle_frameworks(pid: i32) -> Option<std::path::PathBuf> {
    objc2::rc::autoreleasepool(|_| {
        let app = objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
        let path = app.bundleURL()?.path()?.to_string();
        Some(std::path::Path::new(&path).join("Contents/Frameworks"))
    })
}

/// How `wake_steps` ended.
#[derive(Debug, PartialEq)]
pub(super) enum Wake {
    AlreadyOn,
    /// The last set's result (CannotComplete when the deadline came first: asked again later).
    Asked(AXError),
}

/// The wake's calls, each only before `late`: is the tree on (`is_on`), else turn it on (`set`).
/// Errors mostly mean the app is not Electron/Chromium. AXEnhancedUserInterface also changes
/// how some apps animate windows, so it is the fallback for Chromium browsers only.
pub(super) fn wake_steps(chromium: bool, is_on: impl Fn(&str) -> bool, set: impl Fn(&str) -> AXError, late: &dyn Fn() -> bool) -> Wake {
    let cut = Wake::Asked(AXError::CannotComplete);
    if is_on("AXManualAccessibility") {
        return Wake::AlreadyOn;
    }
    if chromium {
        if late() {
            return cut;
        }
        if is_on("AXEnhancedUserInterface") {
            return Wake::AlreadyOn;
        }
    }
    if late() {
        return cut;
    }
    let result = set("AXManualAccessibility");
    if result == AXError::Success || !chromium {
        return Wake::Asked(result);
    }
    if late() {
        return cut;
    }
    Wake::Asked(set("AXEnhancedUserInterface"))
}

pub(super) fn note_wake(pid: i32, took: bool) {
    let mut woken = WOKEN.lock().unwrap_or_else(|p| p.into_inner());
    let woken = woken.get_or_insert_with(HashMap::new);
    if woken.len() >= MAX_PIDS {
        woken.clear();
    }
    woken.insert(pid, took);
}

/// The process's final answer to the wake (`wake_web_tree`), if it gave one.
pub(super) fn took_wake(pid: i32) -> Option<bool> {
    WOKEN.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|woken| woken.get(&pid).copied())
}

/// Remembers that `pid` showed a web area in `node` (`policy::may_show_web`).
pub(super) fn note_web(pid: i32, node: &Node<Element>) {
    fn any_web(node: &Node<Element>) -> bool {
        node.role == "AXWebArea" || node.children.iter().any(any_web)
    }
    if shows_web(pid) || !any_web(node) {
        return;
    }
    // The tree is walked above, outside the lock.
    let mut shows = SHOWS_WEB.lock().unwrap_or_else(|p| p.into_inner());
    if shows.len() >= MAX_PIDS {
        shows.clear();
    }
    shows.insert(pid);
}

/// Whether a read found a web area in `pid` (`note_web`).
pub(super) fn shows_web(pid: i32) -> bool {
    SHOWS_WEB.lock().unwrap_or_else(|p| p.into_inner()).contains(&pid)
}

/// Whether a wake attempt that ended with `result` is final for the process: it worked or
/// the app does not support it. A busy app or a missing permission is asked again next time.
pub(super) fn wake_settled(result: AXError) -> bool {
    !matches!(result, AXError::CannotComplete | AXError::APIDisabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_engines_wait_for_their_tree_to_grow() {
        let none = |_: &str| false;
        assert!(grows_after_wake(true, none), "a Chromium browser");
        assert!(grows_after_wake(false, |f: &str| f == "Electron Framework.framework"), "an Electron app");
        assert!(grows_after_wake(false, |f: &str| f.starts_with("Chromium Embedded")), "a CEF app");
        assert!(!grows_after_wake(false, none), "a Cocoa app that answered success: no 1.5 s wait");
    }
}
