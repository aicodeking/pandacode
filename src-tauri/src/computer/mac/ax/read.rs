//! The batched tree read of one window: what each element costs, which children are read,
//! and the limits that bound it.
use objc2_application_services::AXError;
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use std::{cell::RefCell, collections::HashSet, ptr::NonNull, sync::Arc, time::{Duration, Instant}};

use super::{boolean, count, elements, long_text, point, size, text, value_of, Element, MAX_LONG_TEXT, MAX_TEXT_UNITS, QUICK_SECONDS, TIMEOUT_SECONDS};
use crate::computer::policy::{self, WallNode, SEARCH_LIMIT};
use crate::computer::tree::{side, Node, Side};

const DEPTH: usize = 60;
/// One batched read per element, its children included.
const READ: [&str; 10] = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXValue", "AXEnabled", "AXFocused", "AXPosition", "AXSize", "AXChildren"];
/// `READ` for an element known to hold a long text (`LONG_TEXT`): its length instead of its
/// value, which is then read in pieces of `MAX_TEXT_UNITS` (`text_start`), so a big document
/// is never copied whole over IPC.
const READ_LONG: [&str; 10] = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXNumberOfCharacters", "AXEnabled", "AXFocused", "AXPosition", "AXSize", "AXChildren"];
/// The batched read inside a scroll area, where long lists and documents live: the visible
/// rows and children instead of AXChildren (absent ones cost nothing), so a table of
/// thousands of rows never copies them all, and the text length instead of the value (a text
/// view's document). AXChildren follows in its own call when the element is no list.
const READ_IN_SCROLL: [&str; 11] = ["AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXNumberOfCharacters", "AXEnabled", "AXFocused", "AXPosition", "AXSize", "AXVisibleRows", "AXVisibleChildren"];
const VISIBLE: [&str; 2] = ["AXVisibleRows", "AXVisibleChildren"];
/// Roles whose children can run to thousands: read their visible rows or children instead.
const LONG_LISTS: [&str; 5] = ["AXTable", "AXOutline", "AXList", "AXBrowser", "AXGrid"];
/// Containers without a value of their own: inside a scroll area their value is not asked for.
const NO_VALUE: [&str; 9] = ["AXTable", "AXOutline", "AXList", "AXBrowser", "AXGrid", "AXGroup", "AXWebArea", "AXSplitGroup", "AXLayoutArea"];

/// Where an element's children come from, once its role is known.
#[derive(Debug, PartialEq, Eq)]
enum Children {
    /// AXChildren, already in the batched read.
    Batched,
    /// The visible rows or children, already in the batched read.
    Visible,
    /// AXChildren in a call of its own (the batch left it out).
    Fetch,
    /// A long list read outside a scroll area: its visible rows or children in one more call,
    /// AXChildren from the batch when it has none.
    FetchVisible,
}
fn children_source(role: &str, in_scroll: bool, visible_batched: bool) -> Children {
    let list = LONG_LISTS.contains(&role);
    match (in_scroll, list) {
        (true, true) if visible_batched => Children::Visible,
        (true, _) => Children::Fetch,
        (false, true) => Children::FetchVisible,
        (false, false) => Children::Batched,
    }
}

/// What bounds one tree read: elements left, a wall-clock deadline and the stop check.
pub struct Limits<'a> {
    pub nodes: usize,
    pub deadline: Instant,
    pub cancelled: &'a dyn Fn() -> bool,
    /// Set when the deadline or a stop cut the read short.
    pub cut: bool,
    /// Set when the element budget ran out with elements left unread.
    pub truncated: bool,
    /// Whether to leave out an element of another process (by pid), with its subtree.
    pub skip: &'a dyn Fn(i32) -> bool,
    /// The window's width and height: an element whose frame (already in the batched read)
    /// lies entirely outside it is kept, but its children are not read.
    pub window: Option<[f64; 2]>,
    /// Elements skipped unread because their run of siblings lies outside the window.
    pub outside: usize,
    /// Set when a subtree that may hold elements was left unread (too deep, zero-sized,
    /// another process's, a walled page, or no answer): the read is then not the whole
    /// window, so a screenshot walks it again instead of trusting its web areas. Subtrees off
    /// the window are not counted: they are not in the image either.
    pub skipped: bool,
    /// Set when a web area was left out because its URL could not be read (it may be a
    /// walled page): the read says so.
    pub unknown_page: bool,
}
impl Limits<'_> {
    pub fn exhausted(&mut self) -> bool {
        if !self.cut && (Instant::now() >= self.deadline || (self.cancelled)()) {
            self.cut = true;
        }
        if self.nodes == 0 {
            self.truncated = true;
        }
        self.cut || self.nodes == 0
    }
}

/// The long-text elements (`LONG_TEXT`) as a read started, and those it found: one lock at
/// each end of the read instead of one per element.
struct LongText {
    known: Option<Arc<HashSet<Element>>>,
    found: Vec<Element>,
}
impl LongText {
    fn take() -> Self {
        LongText { known: long_text().clone(), found: Vec::new() }
    }
    fn contains(&self, element: &Element) -> bool {
        self.known.as_ref().is_some_and(|known| known.contains(element))
    }
    fn keep(self) {
        if self.found.is_empty() {
            return;
        }
        let mut kept = long_text();
        let known = Arc::make_mut(kept.get_or_insert_with(Default::default));
        for element in self.found {
            if known.len() >= MAX_LONG_TEXT {
                known.clear();
            }
            known.insert(element);
        }
    }
}

/// Less than this left before a read's deadline: its calls take the 0.25 s timeout, so one
/// app that does not answer cannot carry the read a whole second past it.
const NEAR_DEADLINE: Duration = Duration::from_secs(1);

/// `element` on the 0.25 s timeout while near `deadline` (`NEAR_DEADLINE`), back on the usual
/// one when dropped.
struct QuickNear<'a>(Option<&'a Element>);
impl<'a> QuickNear<'a> {
    fn new(element: &'a Element, deadline: Instant) -> Self {
        let near = deadline.saturating_duration_since(Instant::now()) < NEAR_DEADLINE;
        if near {
            // SAFETY: a local setting on a valid element.
            unsafe { element.0.set_messaging_timeout(QUICK_SECONDS) };
        }
        QuickNear(near.then_some(element))
    }
}
impl Drop for QuickNear<'_> {
    fn drop(&mut self) {
        if let Some(element) = self.0 {
            // SAFETY: as in `new`.
            unsafe { element.0.set_messaging_timeout(TIMEOUT_SECONDS) };
        }
    }
}

impl Element {
    /// One node with its children, `limits` bounding how many elements are read at all and
    /// for how long. A browser extension page read as the root comes back empty.
    pub fn read(&self, origin: (f64, f64), depth: usize, limits: &mut Limits) -> Node<Element> {
        let mut long = LongText::take();
        let node = self.read_in(origin, depth, limits, false, &mut long);
        long.keep();
        node.unwrap_or_else(|| Node { key: self.clone(), role: "AXWebArea".into(), subrole: String::new(), title: String::new(), value: String::new(), chars: None, enabled: true, focused: false, frame: None, other_app: false, children: Vec::new() })
    }

    /// `read`, for an element whose parent is a scroll area when `in_scroll`. None for a
    /// browser extension's page (a password manager's popup or autofill), left out with its
    /// subtree: it lives in the browser's own process, so the app checks do not catch it.
    fn read_in(&self, origin: (f64, f64), depth: usize, limits: &mut Limits, in_scroll: bool, known: &mut LongText) -> Option<Node<Element>> {
        limits.nodes = limits.nodes.saturating_sub(1);
        let _quick = QuickNear::new(self, limits.deadline);
        let mut node = Node { key: self.clone(), role: String::new(), subrole: String::new(), title: String::new(), value: String::new(), chars: None, enabled: true, focused: false, frame: None, other_app: false, children: Vec::new() };
        let long = !in_scroll && known.contains(self);
        let names: &'static [&'static str] = if in_scroll {
            &READ_IN_SCROLL
        } else if long {
            &READ_LONG
        } else {
            &READ
        };
        let Some(values) = self.attributes(names) else {
            limits.skipped = true;
            return Some(node);
        };
        let get = |index: usize| values.get(index).map(|v| &**v);
        node.role = get(0).map(text).unwrap_or_default();
        // One more call per web area only. A URL that cannot be read is walled too.
        if node.role == "AXWebArea" && page_left_out(self.url(), limits) {
            return None;
        }
        node.subrole = get(1).map(text).unwrap_or_default();
        node.title = get(2).map(text).filter(|t| !t.is_empty()).or_else(|| get(3).map(text)).unwrap_or_default();
        if crate::computer::actions::secure_field(&node.role, &node.subrole) {
            // A password field's value never leaves this read.
        } else if in_scroll || long {
            // Index 4 holds the text length; the value is read in a bounded piece.
            match get(4).and_then(count).filter(|_| !NO_VALUE.contains(&node.role.as_str())) {
                Some(length) => {
                    node.value = self.text_start(length);
                    node.chars = (length > MAX_TEXT_UNITS).then_some(length);
                }
                None if long || !NO_VALUE.contains(&node.role.as_str()) => (node.value, node.chars) = self.attribute("AXValue").map(|v| value_of(&v)).unwrap_or_default(),
                None => {}
            }
        } else {
            (node.value, node.chars) = get(4).map(value_of).unwrap_or_default();
            if node.chars.is_some() {
                known.found.push(self.clone());
            }
        }
        node.enabled = get(5).and_then(boolean).unwrap_or(true);
        node.focused = get(6).and_then(boolean).unwrap_or(false);
        if let (Some(p), Some(s)) = (get(7).and_then(point), get(8).and_then(size)) {
            node.frame = Some([p.x - origin.0, p.y - origin.1, s.width, s.height]);
        }
        let off_window = node.frame.zip(limits.window).is_some_and(|(frame, [width, height])| crate::computer::tree::outside(frame, width, height));
        let reads_children = depth < DEPTH && !off_window && node.frame.is_none_or(|[_, _, w, h]| w >= 1.0 && h >= 1.0);
        // Inside a scroll area AXChildren is not in the batch: assume there are some. A
        // subtree off the window is not in a screenshot either: it does not count as skipped.
        if !reads_children && !off_window && (in_scroll || get(9).is_some_and(|v| !elements(v).is_empty())) {
            limits.skipped = true;
        }
        if reads_children {
            let first = |values: &[CFRetained<CFType>]| values.iter().map(|v| elements(v)).find(|list| !list.is_empty());
            let batched_visible = if in_scroll { first(&values[9.min(values.len())..]) } else { None };
            let children = match children_source(&node.role, in_scroll, batched_visible.is_some()) {
                Children::Batched => get(9).map(elements).unwrap_or_default(),
                Children::Visible => batched_visible.unwrap_or_default(),
                Children::Fetch => self.elements("AXChildren"),
                Children::FetchVisible => self.attributes(&VISIBLE).and_then(|v| first(&v)).unwrap_or_else(|| get(9).map(elements).unwrap_or_default()),
            };
            let scroll = node.role == "AXScrollArea";
            let window = limits.window;
            let place = move |frame: Option<[f64; 4]>| window.map_or(Side::In, |[width, height]| side(frame, width, height));
            // A child past the window's edges costs one read, its subtree skipped (`off_window`
            // above); a long run of them is skipped by frame alone (`read_children`).
            node.children = read_children(
                &children,
                limits,
                |child, limits| {
                    // The pid is stored in the element: no IPC.
                    if left_out(child.pid(), limits.skip) {
                        limits.skipped = true;
                        return None;
                    }
                    let read = child.read_in(origin, depth + 1, limits, scroll, known)?;
                    let at = place(read.frame);
                    Some((read, at))
                },
                |child| place(child.frame().map(|[x, y, w, h]| [x - origin.0, y - origin.1, w, h])),
            );
        }
        Some(node)
    }
}

/// Whether a child owned by `pid` is left out with its subtree: another process's the
/// read skips, or an owner that could not be read (unknown is not the target app).
fn left_out(pid: Option<i32>, skip: &dyn Fn(i32) -> bool) -> bool {
    pid.is_none_or(skip)
}

/// Whether a web area with this URL read is left out of the tree with its subtree (walled, or
/// unknown: `policy::url_walled`), marking the read skipped.
fn page_left_out(url: Option<String>, limits: &mut Limits) -> bool {
    if !crate::computer::policy::url_walled(url.as_deref()) {
        return false;
    }
    limits.skipped = true;
    limits.unknown_page |= url.is_none();
    true
}

/// The wall walk's batched read (`Element::wall_read`).
const WALL: [&str; 6] = ["AXRole", "AXChildren", "AXPosition", "AXSize", "AXVisibleRows", "AXVisibleChildren"];

impl Element {
    /// One element for a screenshot's wall walk (`policy::wall_walk`), in one call: its role,
    /// its children (a long list's visible rows or children, as the tree read takes them) and
    /// where its frame lies against `window` (screen points): wholly outside, its subtree is
    /// not in the image. None when it does not answer.
    pub fn wall_read(&self, [x, y, width, height]: [f64; 4]) -> Option<(String, Vec<Element>, Side)> {
        let values = self.attributes(&WALL)?;
        let get = |index: usize| values.get(index).map(|v| &**v);
        let role = get(0).map(text).unwrap_or_default();
        let frame = get(2).and_then(point).zip(get(3).and_then(size));
        let at = side(frame.map(|(p, s)| [p.x - x, p.y - y, s.width, s.height]), width, height);
        let visible = LONG_LISTS.contains(&role.as_str()).then(|| values.get(4..).unwrap_or_default().iter().map(|v| elements(v)).find(|list| !list.is_empty())).flatten();
        let children = visible.unwrap_or_else(|| get(1).map(elements).unwrap_or_default());
        Some((role, children, at))
    }
}

impl Element {
    /// The web areas below this element in one `AXUIElementsForSearchPredicate` call
    /// (`AXFrameSearchKey`, which WebKit and Chromium match on web areas, iframes included),
    /// at most `SEARCH_LIMIT`. Err when it is unsupported or did not answer.
    pub fn search_web_areas(&self) -> Result<Vec<Element>, ()> {
        let key = |k: &'static str| CFString::from_static_str(k);
        let keys = [key("AXSearchKey"), key("AXResultsLimit"), key("AXDirection"), key("AXImmediateDescendantsOnly"), key("AXVisibleOnly")];
        let limit = CFNumber::new_i64(SEARCH_LIMIT as i64);
        let (search, direction) = (key("AXFrameSearchKey"), key("AXDirectionNext"));
        let values: [&CFType; 5] = [&search, &limit, &direction, CFBoolean::new(false), CFBoolean::new(false)];
        let keys: Vec<&CFString> = keys.iter().map(|k| &**k).collect();
        let predicate = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        let mut out: *const CFType = std::ptr::null();
        // SAFETY: a parameterized attribute taking a dictionary; a Copy function's +1 result.
        let error = unsafe { self.0.copy_parameterized_attribute_value(&key("AXUIElementsForSearchPredicate"), &predicate, NonNull::from(&mut out)) };
        let value = NonNull::new(out.cast_mut()).map(|out| unsafe { CFRetained::from_raw(out) });
        match (error, value) {
            (AXError::Success, Some(value)) if value.downcast_ref::<CFArray>().is_some() => Ok(elements(&value)),
            _ => Err(()),
        }
    }

    /// One element for the wall walk (`wall_read`, a web area's URL). The window and web
    /// areas are first searched for the web areas below them (`policy::searched_areas`);
    /// when trusted, those are its only children and are read without their subtrees
    /// (`covered`), and one that is no web area makes the walk incomplete.
    pub fn wall_node(&self, frame: [f64; 4], engine: bool, covered: &RefCell<HashSet<Element>>) -> Option<WallNode<Element>> {
        let (role, children, at) = self.wall_read(frame)?;
        let url = if role == "AXWebArea" && at == Side::In { self.try_url_quick() } else { None };
        if covered.borrow().contains(self) {
            return (role == "AXWebArea").then(|| (role, Vec::new(), url, at));
        }
        let web_area = role == "AXWebArea";
        let searchable = engine && at == Side::In && (web_area || role == "AXWindow");
        let found = searchable.then(|| policy::searched_areas(engine, web_area, self.search_web_areas())).flatten();
        let children = match found {
            Some(areas) => {
                covered.borrow_mut().extend(areas.iter().cloned());
                areas
            }
            None => children,
        };
        Some((role, children.into_iter().map(Element::quick).collect(), url, at))
    }
}

/// `tree::read_siblings` against the read's limits; the siblings skipped by frame alone
/// count as outside.
fn read_children<C, N>(children: &[C], limits: &mut Limits, read: impl FnMut(&C, &mut Limits) -> Option<(N, Side)>, probe: impl FnMut(&C) -> Side) -> Vec<N> {
    let (nodes, skipped) = crate::computer::tree::read_siblings(children, limits, read, probe);
    limits.outside += skipped;
    nodes
}

impl crate::computer::tree::Budget for Limits<'_> {
    fn exhausted(&mut self) -> bool {
        Limits::exhausted(self)
    }
    fn spend(&mut self) {
        self.nodes = self.nodes.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_child_pid_is_skipped() {
        let foreign = |pid: i32| pid != 42;
        assert!(!left_out(Some(42), &foreign), "the target app's own element is read");
        assert!(left_out(Some(7), &foreign), "another process's element is left out");
        assert!(left_out(None, &foreign), "an owner that could not be read is left out");
    }

    /// Live check of `search_web_areas` against a plain walk, which unit tests cannot do:
    /// open a page with iframes (and a docked DevTools) in Safari or Chrome, then
    /// `PANDACODE_SEARCH_PID=<pid> cargo test --lib search_predicate_live -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs Accessibility and a browser window with nested frames"]
    fn search_predicate_live() {
        let pid: i32 = std::env::var("PANDACODE_SEARCH_PID").expect("PANDACODE_SEARCH_PID").parse().unwrap();
        let window = Element::application(pid).elements("AXWindows").into_iter().next().expect("a window");
        let (mut walked, mut queue, mut seen) = (HashSet::new(), vec![window.clone()], 0);
        while let Some(element) = queue.pop() {
            seen += 1;
            assert!(seen < 200_000, "page too big for the live check");
            if element.string("AXRole") == "AXWebArea" {
                walked.insert(element.clone());
            }
            queue.extend(element.elements("AXChildren"));
        }
        let from_window = window.search_web_areas();
        println!("walk: {} web areas in {seen} elements; window search: {:?}", walked.len(), from_window.as_ref().map(Vec::len));
        let mut found: HashSet<Element> = from_window.clone().unwrap_or_default().into_iter().collect();
        for area in walked.iter() {
            let below = area.search_web_areas();
            println!("{:?}: search below → {:?}", area.url(), below.as_ref().map(Vec::len));
            found.extend(below.unwrap_or_default());
        }
        let tops: Vec<&Element> = walked.iter().filter(|area| !found.contains(area)).collect();
        println!("not found by any search (expected: the top-level pages only, when the window search is unsupported): {}", tops.len());
        if from_window.is_ok_and(|areas| !areas.is_empty()) {
            assert!(tops.is_empty(), "a window search that answers must find every web area");
        }
    }

    #[test]
    fn a_visible_sibling_after_an_offscreen_run_is_still_read() {
        let (never, keep) = (|| false, |_: i32| false);
        let mut limits = Limits { nodes: 100, deadline: Instant::now() + std::time::Duration::from_secs(5), cancelled: &never, cut: false, truncated: false, skip: &keep, window: Some([800.0, 600.0]), outside: 0, skipped: false, unknown_page: false };
        // Five children below the window's bottom edge, then a visible one; 3 is skipped.
        let children = vec![1, 2, 3, 4, 5, 6];
        let read = read_children(
            &children,
            &mut limits,
            |child, limits| {
                limits.nodes -= 1;
                (*child != 3).then_some((*child, if *child < 6 { Side::After } else { Side::In }))
            },
            |_| unreachable!("a short run is read"),
        );
        assert_eq!(read, [1, 2, 4, 5, 6], "the visible sibling 6 is read");
        let mut tight = Limits { nodes: 2, ..limits };
        let read = read_children(
            &[1, 2, 3],
            &mut tight,
            |child, limits| {
                limits.nodes -= 1;
                Some((*child, Side::In))
            },
            |_| Side::In,
        );
        assert_eq!(read, [1, 2], "the budget still applies");
        assert!(tight.truncated, "and says so");
        assert_eq!(READ[9], "AXChildren", "read index 9");
        assert_eq!(READ_IN_SCROLL[9..], VISIBLE, "read indices 9 and 10 inside a scroll area");
        assert_eq!((READ[4], READ_IN_SCROLL[4], READ_LONG[4]), ("AXValue", "AXNumberOfCharacters", "AXNumberOfCharacters"), "index 4: the value, or the text length where values run long");
        let without_value = |names: &[&'static str]| names.iter().enumerate().filter(|(i, _)| *i != 4).map(|(_, n)| *n).collect::<Vec<_>>();
        assert_eq!(without_value(&READ[..9]), without_value(&READ_IN_SCROLL[..9]));
        assert_eq!(without_value(&READ), without_value(&READ_LONG));
    }

    /// Reads `children` (each its `Side`) the way `read_in` does; returns what was read, how
    /// many reads and probes it took, the limits' outside count and whether the read was cut.
    fn read_sides(children: &[Side]) -> (Vec<usize>, usize, usize, bool) {
        let (never, keep) = (|| false, |_: i32| false);
        let mut limits = Limits { nodes: 10_000, deadline: Instant::now() + std::time::Duration::from_secs(5), cancelled: &never, cut: false, truncated: false, skip: &keep, window: Some([800.0, 600.0]), outside: 0, skipped: false, unknown_page: false };
        let indices: Vec<usize> = (0..children.len()).collect();
        let calls = std::cell::Cell::new(0);
        let read = read_children(
            &indices,
            &mut limits,
            |index, limits| {
                calls.set(calls.get() + 1);
                limits.nodes -= 1;
                Some((*index, children[*index]))
            },
            |index| {
                calls.set(calls.get() + 1);
                children[*index]
            },
        );
        let visible = read.into_iter().filter(|index| children[*index] == Side::In).collect();
        assert!(!limits.skipped, "an off-window run is not in a screenshot: the read can still be reused for one");
        (visible, calls.get(), limits.outside, limits.cut)
    }

    #[test]
    fn a_long_offscreen_run_is_skipped_not_read() {
        let mut list = vec![Side::In; 30];
        list.resize(3000, Side::After);
        let (visible, calls, outside, cut) = read_sides(&list);
        assert_eq!(visible.len(), 30);
        assert!(calls <= 62, "{calls} reads for 3000 children with 30 visible");
        assert_eq!(outside, 3000 - 62, "the rest is counted as outside");
        assert!(!cut, "no deadline hit");
        // Scrolled down: 1000 above the window, 30 in it, the rest below.
        let mut scrolled = vec![Side::Before; 1000];
        scrolled.extend([Side::In; 30]);
        scrolled.resize(3000, Side::After);
        let (visible, calls, _, cut) = read_sides(&scrolled);
        assert_eq!(visible, (1000..1030).collect::<Vec<_>>(), "every visible child after the run above is read");
        assert!(calls <= 32 + 24 + 30 + 32, "{calls} reads and probes");
        assert!(!cut);
    }

    #[test]
    fn long_lists_never_copy_all_their_children_inside_a_scroll_area() {
        assert_eq!(children_source("AXTable", true, true), Children::Visible, "visible rows from the batch");
        assert_eq!(children_source("AXOutline", true, false), Children::Fetch, "no visible rows: AXChildren on its own");
        assert_eq!(children_source("AXWebArea", true, false), Children::Fetch, "not a list: AXChildren on its own");
        assert_eq!(children_source("AXGroup", false, false), Children::Batched, "everywhere else one batched read");
        assert_eq!(children_source("AXList", false, false), Children::FetchVisible, "a list outside a scroll area still shows only its visible rows");
    }

    #[test]
    fn a_web_area_with_an_unknown_url_is_left_out_and_marked() {
        let (never, keep) = (|| false, |_: i32| false);
        let mut limits = Limits { nodes: 10, deadline: Instant::now() + std::time::Duration::from_secs(5), cancelled: &never, cut: false, truncated: false, skip: &keep, window: None, outside: 0, skipped: false, unknown_page: false };
        assert!(!page_left_out(Some("https://example.com/".into()), &mut limits) && !page_left_out(Some(String::new()), &mut limits));
        assert!(!limits.skipped && !limits.unknown_page, "ordinary pages are read");
        assert!(page_left_out(Some("chrome-extension://vault/popup.html".into()), &mut limits));
        assert!(limits.skipped && !limits.unknown_page, "a known walled page: skipped, no unknown note");
        assert!(page_left_out(None, &mut limits), "an unknown URL: left out with its subtree");
        assert!(limits.unknown_page);
    }

    #[test]
    fn an_empty_budget_marks_the_read_truncated() {
        let never = || false;
        let keep = |_: i32| false;
        let mut limits = Limits { nodes: 1, deadline: Instant::now() + std::time::Duration::from_secs(5), cancelled: &never, cut: false, truncated: false, skip: &keep, window: None, outside: 0, skipped: false, unknown_page: false };
        assert!(!limits.exhausted() && !limits.truncated);
        limits.nodes = 0;
        assert!(limits.exhausted());
        assert!(limits.truncated && !limits.cut, "out of budget is truncation, not a partial read");
    }
}
