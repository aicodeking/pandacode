//! The walls around web pages: whether an element is in a walled page, and the web areas
//! (and their URLs) a window screenshot would show.
use std::time::{Duration, Instant};

use super::ax::Element;
use super::wake::{took_wake, SHOWS_WEB};
use super::{seen, Read, Target};
use crate::computer::tree::{self, Node};

/// Whether the element behind a ref of this session's snapshots of `bundle` is now in a
/// browser extension or password page: its web area's URL is read again (one call). An
/// element the reads do not know is checked by walking up (`Element::in_extension`) to the
/// first ancestor they know, whose recorded web area then decides.
pub fn in_walled_page(session: &str, bundle: &str, element: &Element) -> bool {
    let area_of = |element: &Element| seen::with(session, bundle, false, |seen| seen.areas.get(element).cloned()).flatten();
    let walled = |area: Option<Element>| area.is_some_and(|area| crate::computer::policy::url_walled(area.url().as_deref()));
    match area_of(element) {
        Some(area) => walled(area),
        // A point hit or an element the reads never saw: walked up, unless the app is known to
        // show no web page (then no element of it can be in one).
        None => may_show_web(bundle, element.pid()) && element.in_extension(|parent| area_of(parent).map(walled)),
    }
}

/// `policy::may_show_web` for app `bundle` of process `pid` (None: unknown, so it may).
pub fn may_show_web(bundle: &str, pid: Option<i32>) -> bool {
    let Some(pid) = pid else { return true };
    let seen_web = SHOWS_WEB.lock().unwrap_or_else(|p| p.into_inner()).contains(&pid);
    crate::computer::policy::may_show_web(bundle, took_wake(pid), seen_web)
}

/// The most elements, and the longest time, a screenshot's web-area walk takes.
pub(super) const WALL_NODES: usize = 3000;
pub(super) const WALL_TIME: Duration = Duration::from_millis(400);

/// The web areas of one read that saw the whole window (`Read::areas`).
#[derive(Clone, PartialEq)]
pub struct WebAreas {
    pub(super) window: Element,
    pub(super) areas: Vec<Element>,
}

/// Every web area under `node`.
pub(super) fn collect_areas(node: &Node<Element>, out: &mut Vec<Element>) {
    if node.role == "AXWebArea" {
        out.push(node.key.clone());
    }
    for child in &node.children {
        collect_areas(child, out);
    }
}

/// The AXURLs of the target window's web areas and whether they are all of them, for
/// `policy::screenshot_allowed`. An app known to show no web page (`policy::may_show_web`)
/// is not walked: none, complete. `read`: this call's read, whose web areas are reused (their
/// URLs read again, 0.25 s each) when it read the whole of this same window; otherwise a
/// breadth-first walk of the window (`policy::wall_walk`: `Element::wall_node`, one call per
/// element, pruned like the tree read by the window frame and visible rows; the URL only for
/// a web area; the window and each web area of a known engine first searched for the web
/// areas below it, whose subtrees are then not walked) within `WALL_NODES` and `WALL_TIME`. Anything cut
/// short or unanswered makes it incomplete, so the screenshot is refused.
pub fn web_area_urls(target: &Target, cancelled: &dyn Fn() -> bool, read: Option<&Read>) -> (Vec<String>, bool) {
    let (urls, complete, _) = web_area_check(target, cancelled, read);
    (urls, complete)
}

/// `web_area_urls`, also handing back the window's web areas when the check was complete
/// (for `recheck_web_areas` later). None when incomplete, or for an app known to show none.
pub fn web_area_check(target: &Target, cancelled: &dyn Fn() -> bool, read: Option<&Read>) -> (Vec<String>, bool, Option<WebAreas>) {
    let pid = target.app.pid;
    if !may_show_web(&target.app.bundle_id, Some(pid)) {
        return (Vec::new(), true, None);
    }
    if let Some(known) = read.and_then(|read| read.areas.as_ref()).filter(|known| known.window == target.window) {
        let urls: Option<Vec<String>> = known.areas.iter().map(Element::try_url_quick).collect();
        return urls.map_or((Vec::new(), false, None), |urls| (urls, true, Some(known.clone())));
    }
    let deadline = Instant::now() + WALL_TIME;
    let stopped = || cancelled() || Instant::now() >= deadline;
    let engine = crate::computer::policy::search_engine(&target.app.bundle_id, took_wake(pid) == Some(true));
    let covered = std::cell::RefCell::new(std::collections::HashSet::new());
    let found = std::cell::RefCell::new(Vec::new());
    let (urls, complete) = crate::computer::policy::wall_walk(target.window.clone(), Some(WALL_NODES), &stopped, |element| {
        let node = element.wall_node(target.frame, engine, &covered);
        if let Some((role, _, _, tree::Side::In)) = &node {
            let mut found = found.borrow_mut();
            if role == "AXWebArea" && !found.contains(element) {
                found.push(element.clone());
            }
        }
        node
    });
    let areas = complete.then(|| WebAreas { window: target.window.clone(), areas: found.into_inner() });
    (urls, complete, areas)
}

/// The URLs of web areas a complete check found (`web_area_check`), read again (0.25 s each);
/// for an engine app (`policy::search_engine`) the window is searched once for web areas too.
/// Incomplete (fail closed) for another window, a stop, any URL or search that did not answer,
/// or a web area the list does not hold.
pub fn recheck_web_areas(target: &Target, areas: &WebAreas, cancelled: &dyn Fn() -> bool) -> (Vec<String>, bool) {
    if areas.window != target.window {
        return (Vec::new(), false);
    }
    let urls: Vec<Option<String>> = areas.areas.iter().map(|area| if cancelled() { None } else { area.try_url_quick() }).collect();
    let engine = crate::computer::policy::search_engine(&target.app.bundle_id, took_wake(target.app.pid) == Some(true));
    let search = engine.then(|| if cancelled() { Err(()) } else { target.window.search_web_areas() });
    recheck_result(urls, search, &areas.areas)
}

/// `recheck_web_areas` from its reads: complete only when every URL was read and the search
/// (if any) answered with no web area outside `known`.
pub(super) fn recheck_result<E: PartialEq>(urls: Vec<Option<String>>, search: Option<Result<Vec<E>, ()>>, known: &[E]) -> (Vec<String>, bool) {
    let Some(urls) = urls.into_iter().collect::<Option<Vec<String>>>() else { return (Vec::new(), false) };
    let searched = search.is_none_or(|found| found.is_ok_and(|found| found.iter().all(|area| known.contains(area))));
    (urls, searched)
}
