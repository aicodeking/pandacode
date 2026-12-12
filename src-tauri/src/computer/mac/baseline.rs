//! The node tree of the last whole read, and the merge of subtrees read again into it: the read
//! after an act re-reads only the elements the app said changed (`settle::notified`) when it
//! can, and the usual diff follows. Pure over nodes; `mac::merged_read` does the reading.
use std::{cell::RefCell, collections::HashMap, hash::Hash, sync::Arc, time::{Duration, Instant}};

use super::ax::{Element, Limits};
use super::{Read, Target};
use crate::computer::tree::{self, Node};

/// A kept baseline; reads compare equal when they hold the same one.
#[derive(Clone)]
pub struct Kept(pub Arc<Baseline<Element>>);
impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The longest the subtree reads of one merge may take before it gives up for a full read.
const SUBTREE_TIME: Duration = Duration::from_millis(250);

/// The elements the subtree reads of one merge may read: the anchors' size now (`anchored`)
/// plus room to grow by a screenful of lines; the line cap limits what is shown.
pub fn subtree_budget(anchored: usize) -> usize {
    anchored.saturating_add(super::DEFAULT_NODES)
}

/// The read after an act from this session's kept tree of the same window (same frame) and
/// the elements the app `notified` (`merged_read_with`), recorded and diffed like a full read
/// with the default cap. None, for a full read, also when there is no whole baseline or the
/// batch sent synthetic input to an app that may be a web engine: a page changes where
/// nothing notified (`settle::notified` already refuses a list that may have lost some).
/// `deadline`: the read's whole time, shared with the full read that follows a failed merge.
pub fn merged_read(session: &str, target: &Target, notified: &[Element], cancelled: &dyn Fn() -> bool, deadline: Instant) -> Option<Read> {
    let since = super::seen::generation();
    let (bundle, pid) = (&target.app.bundle_id, target.app.pid);
    let armed = super::settle::armed_at(pid)?;
    if super::input::posted_since(armed) && super::may_show_web(bundle, Some(pid)) {
        return None;
    }
    let kept = super::kept_tree(session, bundle)?;
    let base = &kept.0;
    let [x, y, width, height] = target.frame;
    let deadline = deadline.min(Instant::now() + SUBTREE_TIME);
    let late = || cancelled() || Instant::now() >= deadline;
    let foreign = RefCell::new(HashMap::new());
    let skip = |other: i32| other != pid && *foreign.borrow_mut().entry(other).or_insert_with(|| super::foreign_denied(other));
    let limits = RefCell::new(Limits { nodes: 0, deadline, cancelled, cut: false, truncated: false, skip: &skip, window: Some([width, height]), outside: 0, skipped: false, unknown_page: false });
    let credited = std::cell::Cell::new(false);
    let read_subtree = |anchor: &Anchor<Element>, anchored: usize| {
        let mut limits = limits.borrow_mut();
        // Budgeted by the subtrees' own size, not the whole tree's: set once for all of them.
        if !credited.replace(true) {
            limits.nodes = subtree_budget(anchored);
        }
        let mut node = anchor.key.read((x, y), anchor.depth, &mut limits);
        if limits.cut || limits.truncated || limits.unknown_page {
            return None;
        }
        super::mark_other_apps(&mut node, pid, &mut HashMap::new());
        Some(node)
    };
    let read_state = |key: &Element| if late() { None } else { key.states() };
    let probe = |key: &Element| if late() { None } else { key.child_probe((x, y)) };
    let merged = merged_read_with(base, &target.window, target.frame, notified, probe, read_subtree, read_state)?;
    super::note_web(pid, &merged);
    let whole = base.whole && !limits.borrow().skipped;
    let areas = whole.then(|| {
        let mut areas = Vec::new();
        super::collect_areas(&merged, &mut areas);
        super::WebAreas { window: target.window.clone(), areas }
    });
    // A base cut by the element budget or missing a page stays so: the merge read nothing
    // past what it held.
    let shape = super::Shape { partial: false, truncated: base.truncated, outside: base.outside };
    let read = super::record_since(session, bundle, &merged, super::DEFAULT_NODES, shape, false, super::Filter::default(), since);
    let tree = Kept(Arc::new(Baseline { root: merged, window: target.window.clone(), frame: target.frame, outside: base.outside, whole, truncated: base.truncated, unknown_page: base.unknown_page }));
    Some(Read { areas, unknown_page: base.unknown_page, tree: Some(tree), ..read })
}

/// The merged tree, over any keys: `base` must be of `window` at `frame`; only the subtrees of
/// the `notified` elements (`anchors`; a notified window or web area by its changed direct
/// children, `expand` with `probe`) are read again (`read_subtree`, given the anchors' total
/// size: None when the read failed, was cut, truncated or met an unknown page) and merged in, and the focused and disabled
/// nodes elsewhere get their state read again (`read_state`: enabled, focused; one call each).
/// None, for a full read, when the window or frame differ, the anchors say so, a subtree read
/// fails, changes role or lands outside the window, or a state read fails.
pub fn merged_read_with<K: Clone + Eq + Hash>(
    base: &Baseline<K>,
    window: &K,
    frame: [f64; 4],
    notified: &[K],
    probe: impl Fn(&K) -> Option<Probe<K>>,
    mut read_subtree: impl FnMut(&Anchor<K>, usize) -> Option<Node<K>>,
    mut read_state: impl FnMut(&K) -> Option<(bool, bool)>,
) -> Option<Node<K>> {
    if base.window != *window || base.frame != frame {
        return None;
    }
    let [_, _, width, height] = frame;
    // ponytail: a notified window or web area is trusted to have changed only where a direct
    // child's frame or child list did; deeper changes notify their own elements (created,
    // destroyed, value), which are read again or force a full read.
    let notified = expand(&base.root, notified, probe)?;
    let Plan { anchors, refresh } = anchors(&base.root, &notified)?;
    let anchored = anchors.iter().map(|a| a.size).sum();
    let mut fresh = Vec::with_capacity(anchors.len());
    for anchor in &anchors {
        let mut node = read_subtree(anchor, anchored)?;
        if node.role != anchor.role || node.frame.is_some_and(|frame| tree::outside(frame, width, height)) {
            return None;
        }
        tree::prune_outside(&mut node, width, height);
        fresh.push(node);
    }
    // One call each: a focused or disabled node elsewhere may have changed state silently.
    let mut states = Vec::with_capacity(refresh.len());
    for key in refresh {
        let (enabled, focused) = read_state(&key)?;
        states.push((key, enabled, focused));
    }
    merge(&base.root, fresh, &states)
}

/// A window's tree as a whole read left it (pruned, other apps marked, open menus in), with
/// what a merge must match: the window frame it was read against (frames are relative to it)
/// and whether it was whole enough for its web areas to stand for the window's.
pub struct Baseline<K> {
    pub root: Node<K>,
    pub window: K,
    pub frame: [f64; 4],
    /// Elements left out as outside the window, kept for the read's note.
    pub outside: usize,
    /// Nothing was skipped (`Limits::skipped`): its web areas are all the window's.
    pub whole: bool,
    /// The read stopped at its element budget: the tree holds only what it reached, and a
    /// merge reads again only inside it.
    pub truncated: bool,
    /// A web area was left out because its URL could not be read (`Limits::unknown_page`).
    pub unknown_page: bool,
}

/// Subtrees read again at most; past it (or past the notified cap) everything is read.
pub const MAX_ANCHORS: usize = 16;

/// One subtree to read again: its root, its depth in the tree (the read's depth cap counts
/// from the window), its role (the element read again must still have it) and its size now.
#[derive(Debug, PartialEq)]
pub struct Anchor<K> {
    pub key: K,
    pub depth: usize,
    pub role: String,
    pub size: usize,
}

pub fn size<K>(node: &Node<K>) -> usize {
    1 + node.children.iter().map(size).sum::<usize>()
}

/// The node keyed `key` and its ancestors, root first.
fn find<'a, K: PartialEq>(node: &'a Node<K>, key: &K, path: &mut Vec<&'a Node<K>>) -> bool {
    path.push(node);
    if node.key == *key || node.children.iter().any(|child| find(child, key, path)) {
        return true;
    }
    path.pop();
    false
}

/// Nodes the tree shows focused or disabled (the root aside): their state can change with no
/// notification of their own (focus moving away, a button enabled by typing). Hidden ones
/// (smaller than a point, with what they hold: not shown) and ones outside the window
/// (`window`: its width and height, when known) are left out.
fn stateful<K: Clone>(node: &Node<K>, root: bool, window: Option<(f64, f64)>, out: &mut Vec<K>) {
    let hidden = node.frame.is_some_and(|[_, _, w, h]| w < 1.0 || h < 1.0);
    let off = node.frame.zip(window).is_some_and(|(frame, (width, height))| tree::outside(frame, width, height));
    if !root && (hidden || off) {
        return;
    }
    if !root && (node.focused || !node.enabled) {
        out.push(node.key.clone());
    }
    for child in &node.children {
        stateful(child, false, window, out);
    }
}

fn contains<K: PartialEq>(node: &Node<K>, key: &K) -> bool {
    node.key == *key || node.children.iter().any(|child| contains(child, key))
}

/// What a merged read does: read `anchors` again whole, and read only the enabled and
/// focused state of the `refresh` nodes (shown focused or disabled, outside every anchor).
#[derive(Debug, PartialEq)]
pub struct Plan<K> {
    pub anchors: Vec<Anchor<K>>,
    pub refresh: Vec<K>,
}

/// Nodes refreshed at most (one call each); past it everything is read.
pub const MAX_REFRESH: usize = 64;

/// The subtrees to read again for the `notified` elements: each one, or its parent when that
/// is a scroll area (a scroll area's children are read differently, so a child is never
/// read on its own); one inside another is read with the outer one. The nodes shown focused
/// or disabled outside them get a state refresh (`Plan::refresh`), which does not count
/// against `MAX_ANCHORS`. None (read everything) when a notified element is not in the
/// tree, an anchor would be the window itself, a web area (a page's root: too big) or a
/// scroll area's child, or there would be more than `MAX_ANCHORS` anchors or `MAX_REFRESH`
/// refreshes. A notified window or web area goes through `expand` first.
pub fn anchors<K: Clone + PartialEq>(root: &Node<K>, notified: &[K]) -> Option<Plan<K>> {
    let mut found: Vec<(Anchor<K>, Vec<K>)> = Vec::new();
    for key in notified {
        let mut path = Vec::new();
        if !find(root, key, &mut path) {
            return None;
        }
        if path.len() >= 2 && path[path.len() - 2].role == "AXScrollArea" {
            path.pop();
        }
        let depth = path.len() - 1;
        let node = path[depth];
        let in_scroll = depth >= 1 && path[depth - 1].role == "AXScrollArea";
        if depth == 0 || node.role == "AXWebArea" || in_scroll {
            return None;
        }
        let ancestors = path[..depth].iter().map(|n| n.key.clone()).collect();
        if !found.iter().any(|(a, _)| a.key == node.key) {
            found.push((Anchor { key: node.key.clone(), depth, role: node.role.clone(), size: size(node) }, ancestors));
        }
    }
    let inner = |ancestors: &[K]| found.iter().any(|(other, _)| ancestors.contains(&other.key));
    let anchors: Vec<Anchor<K>> = found.iter().filter(|(_, ancestors)| !inner(ancestors)).map(|(a, _)| Anchor { key: a.key.clone(), depth: a.depth, role: a.role.clone(), size: a.size }).collect();
    if anchors.len() > MAX_ANCHORS {
        return None;
    }
    let roots: Vec<&Node<K>> = anchors.iter().filter_map(|a| {
        let mut path = Vec::new();
        find(root, &a.key, &mut path).then(|| path[path.len() - 1])
    }).collect();
    let mut refresh = Vec::new();
    stateful(root, true, root.frame.map(|[_, _, width, height]| (width, height)), &mut refresh);
    refresh.retain(|key| !roots.iter().any(|node| contains(node, key)));
    (refresh.len() <= MAX_REFRESH).then_some(Plan { anchors, refresh })
}

/// A notified container's direct children as they are now: key, frame relative to the
/// window, and their own children's keys. Read by `Element::child_probe`.
pub type Probe<K> = Vec<(K, Option<[f64; 4]>, Vec<K>)>;

/// The direct children read again at most for a notified window or web area.
pub const MAX_PROBED: usize = 32;

/// `notified` with each notified window or web area (which `anchors` would refuse) swapped
/// for its direct children whose frame or children changed, from `probe` (its children now,
/// one cheap call each). None (read everything) when a probe fails, holds more than
/// `MAX_PROBED` children, or its children are not the ones the tree holds (a child came or
/// went; the tree's root may also hold open menus, which are not the window's children).
pub fn expand<K: Clone + PartialEq>(root: &Node<K>, notified: &[K], probe: impl Fn(&K) -> Option<Probe<K>>) -> Option<Vec<K>> {
    let mut out = Vec::new();
    for key in notified {
        let mut path = Vec::new();
        let container = find(root, key, &mut path) && (path.len() == 1 || path[path.len() - 1].role == "AXWebArea");
        if !container {
            out.push(key.clone());
            continue;
        }
        let node = path[path.len() - 1];
        let now = probe(key).filter(|now| now.len() <= MAX_PROBED)?;
        let menu = |child: &Node<K>| path.len() == 1 && child.role == "AXMenu";
        let kept: Vec<&Node<K>> = node.children.iter().filter(|child| !menu(child)).collect();
        if kept.len() != now.len() || kept.iter().zip(&now).any(|(child, (key, ..))| child.key != *key) {
            return None;
        }
        for (child, (key, frame, children)) in kept.iter().zip(&now) {
            let same = child.frame == *frame && child.children.iter().map(|c| &c.key).eq(children.iter());
            if !same {
                out.push(key.clone());
            }
        }
    }
    Some(out)
}

/// A new tree: `root` with each node keyed like a `fresh` subtree's root replaced by that
/// subtree (moved in, not copied), and the enabled and focused state of each node keyed in
/// `states` set to it; one walk, the rest copied once. None when a fresh subtree has no
/// place in it.
pub fn merge<K: Clone + Eq + Hash>(root: &Node<K>, fresh: Vec<Node<K>>, states: &[(K, bool, bool)]) -> Option<Node<K>> {
    fn walk<K: Clone + Eq + Hash>(node: &Node<K>, fresh: &mut HashMap<K, Node<K>>, states: &HashMap<&K, (bool, bool)>, placed: &mut usize) -> Node<K> {
        if let Some(new) = fresh.remove(&node.key) {
            *placed += 1;
            return new;
        }
        let mut out = node.clone_shallow();
        if let Some((enabled, focused)) = states.get(&node.key) {
            (out.enabled, out.focused) = (*enabled, *focused);
        }
        out.children = node.children.iter().map(|child| walk(child, fresh, states, placed)).collect();
        out
    }
    let wanted = fresh.len();
    // Lookups by key: one walk stays linear in the tree, whatever the number of subtrees.
    let mut fresh: HashMap<K, Node<K>> = fresh.into_iter().map(|node| (node.key.clone(), node)).collect();
    let states: HashMap<&K, (bool, bool)> = states.iter().map(|(key, enabled, focused)| (key, (*enabled, *focused))).collect();
    let mut placed = 0;
    let merged = walk(root, &mut fresh, &states, &mut placed);
    (placed == wanted).then_some(merged)
}

impl<K: Clone> Node<K> {
    /// The node without its children.
    fn clone_shallow(&self) -> Node<K> {
        Node { key: self.key.clone(), role: self.role.clone(), subrole: self.subrole.clone(), title: self.title.clone(), value: self.value.clone(), chars: self.chars, enabled: self.enabled, focused: self.focused, frame: self.frame, other_app: self.other_app, children: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer::tree::{diff, render, Refs, Show};

    fn node(key: u32, role: &str, title: &str, children: Vec<Node<u32>>) -> Node<u32> {
        Node { key, role: role.into(), title: title.into(), enabled: true, children, ..Default::default() }
    }

    /// window 1 > group 2 > [button 3 "Save", field 4 "" , scroll 5 > text 6], web 7 > link 8
    fn window() -> Node<u32> {
        node(1, "AXWindow", "Doc", vec![
            node(2, "AXGroup", "", vec![node(3, "AXButton", "Save", vec![]), node(4, "AXTextField", "Name", vec![]), node(5, "AXScrollArea", "", vec![node(6, "AXTextArea", "Body", vec![])])]),
            node(7, "AXWebArea", "Page", vec![node(8, "AXLink", "Home", vec![])]),
        ])
    }

    fn keys(plan: &Plan<u32>) -> Vec<u32> {
        plan.anchors.iter().map(|a| a.key).collect()
    }

    #[test]
    fn anchors_are_the_notified_nodes_or_their_scroll_area() {
        let tree = window();
        assert_eq!(keys(&anchors(&tree, &[4]).unwrap()), vec![4]);
        assert_eq!(anchors(&tree, &[4]).unwrap().anchors[0], Anchor { key: 4, depth: 2, role: "AXTextField".into(), size: 1 });
        assert_eq!(keys(&anchors(&tree, &[6]).unwrap()), vec![5], "a scroll area's child is read with it");
        assert_eq!(keys(&anchors(&tree, &[8]).unwrap()), vec![8], "a link in a page");
        assert_eq!(keys(&anchors(&tree, &[4, 2, 4]).unwrap()), vec![2], "inner and repeated ones go with the outer one");
    }

    #[test]
    fn anchors_fall_back_to_a_full_read() {
        let tree = window();
        assert_eq!(anchors(&tree, &[99]), None, "an element the tree does not hold (new)");
        assert_eq!(anchors(&tree, &[1]), None, "the window");
        assert_eq!(anchors(&tree, &[7]), None, "a page's web area");
        let many: Vec<Node<u32>> = (100..100 + MAX_ANCHORS as u32 + 1).map(|k| node(k, "AXButton", "b", vec![])).collect();
        assert_eq!(anchors(&node(1, "AXWindow", "", vec![node(2, "AXGroup", "", many)]), &(100..100 + MAX_ANCHORS as u32 + 1).collect::<Vec<_>>()), None);
        let nested = node(1, "AXWindow", "", vec![node(2, "AXScrollArea", "", vec![node(3, "AXScrollArea", "", vec![node(4, "AXTextArea", "", vec![])])])]);
        assert_eq!(anchors(&nested, &[4]), None, "a scroll area inside a scroll area");
    }

    #[test]
    fn focused_and_disabled_nodes_get_a_state_refresh() {
        let mut tree = window();
        tree.children[0].children[0].enabled = false;
        tree.children[0].children[1].focused = true;
        let plan = anchors(&tree, &[8]).unwrap();
        assert_eq!((keys(&plan), plan.refresh), (vec![8], vec![3, 4]));
        assert_eq!(anchors(&tree, &[2]).unwrap().refresh, Vec::<u32>::new(), "inside an anchor they are read with it");
        let refreshed = merge(&tree, vec![], &[(3, true, false), (4, true, false)]).unwrap();
        assert!(refreshed.children[0].children[0].enabled && !refreshed.children[0].children[1].focused);
        assert!(!tree.children[0].children[0].enabled, "the baseline is not changed");
    }

    #[test]
    fn disabled_chrome_does_not_force_a_full_read() {
        let mut buttons: Vec<Node<u32>> = (100..120).map(|k| Node { enabled: false, ..node(k, "AXButton", "b", vec![]) }).collect();
        buttons.push(node(4, "AXTextField", "Name", vec![]));
        let tree = node(1, "AXWindow", "Mail", vec![node(2, "AXToolbar", "", buttons)]);
        let plan = anchors(&tree, &[4]).expect("no full read");
        assert_eq!(keys(&plan), vec![4], "one subtree read again");
        assert_eq!(plan.refresh, (100..120).collect::<Vec<_>>(), "the disabled buttons only get their state read");
        let many: Vec<Node<u32>> = (100..100 + MAX_REFRESH as u32 + 1).map(|k| Node { enabled: false, ..node(k, "AXButton", "b", vec![]) }).collect();
        assert_eq!(anchors(&node(1, "AXWindow", "", many), &[]), None, "past MAX_REFRESH: a full read");
    }

    #[test]
    fn a_notified_window_or_page_reads_only_its_changed_children() {
        let mut tree = window();
        tree.children[0].frame = Some([0.0, 0.0, 10.0, 10.0]);
        tree.children.push(node(9, "AXMenu", "", vec![]));
        let now = |group_frame: [f64; 4], web_kids: Vec<u32>| move |key: &u32| match key {
            1 => Some(vec![(2, Some(group_frame), vec![3, 4, 5]), (7, None, web_kids.clone())]),
            7 => Some(vec![(8, None, vec![])]),
            _ => None,
        };
        let same = now([0.0, 0.0, 10.0, 10.0], vec![8]);
        assert_eq!(expand(&tree, &[1, 4], &same), Some(vec![4]), "nothing moved: the open menu is not a window child");
        assert_eq!(expand(&tree, &[1], now([0.0, 5.0, 10.0, 10.0], vec![8])), Some(vec![2]), "a moved child");
        assert_eq!(expand(&tree, &[1], now([0.0, 0.0, 10.0, 10.0], vec![8, 10])), Some(vec![7]), "a child that gained children");
        assert_eq!(expand(&tree, &[7], &same), Some(vec![]), "a page whose children held still");
        let gone = |_: &u32| Some(vec![(2, None, vec![])]);
        assert_eq!(expand(&tree, &[1], gone), None, "a child went: full read");
        assert_eq!(expand(&tree, &[1], |_: &u32| None), None, "an unanswered probe: full read");
        let crowd = |_: &u32| Some((0..MAX_PROBED as u32 + 1).map(|k| (k, None, vec![])).collect());
        assert_eq!(expand(&tree, &[7], crowd), None, "too many children: full read");
        assert_eq!(anchors(&tree, &expand(&tree, &[1], now([0.0, 5.0, 10.0, 10.0], vec![8])).unwrap()).map(|p| keys(&p)), Some(vec![2]));
    }

    #[test]
    fn a_merge_replaces_subtrees_and_the_diff_shows_it() {
        let before = window();
        let mut refs = Refs::default();
        let (old, _) = render(&before, &mut refs, 100);
        let typed = Node { value: "Ada".into(), ..node(4, "AXTextField", "Name", vec![]) };
        let emptied = node(5, "AXScrollArea", "", vec![]);
        let merged = merge(&before, vec![typed, emptied], &[]).unwrap();
        assert_eq!(before.children[0].children[1].value, "", "the baseline is not changed");
        let (new, _) = render(&merged, &mut refs, 100);
        let ids: Vec<u32> = old.iter().filter(|l| !l.text.contains("textarea")).map(|l| l.id).collect();
        assert_eq!(new.iter().map(|l| l.id).collect::<Vec<_>>(), ids, "refs stay the same");
        let changes = diff(&old, &new, false, false, Show::default()).unwrap();
        assert!(changes.lines().any(|l| l.starts_with("~ e") && l.ends_with(" textfield \"Name\" =\"Ada\"")), "{changes}");
        assert!(changes.lines().any(|l| l.strip_prefix("- e").is_some_and(|id| id.parse::<u32>().is_ok())), "a removed node shows as removed: {changes}");
        assert!(!changes.contains("+"), "{changes}");
    }

    #[test]
    fn merged_read_falls_back_to_a_full_read_when_unsure() {
        let mut before = window();
        before.children[0].children[1].focused = true;
        before.children[0].children[2].frame = Some([0.0, 0.0, 50.0, 50.0]);
        let base = Baseline { root: before.clone(), window: 1, frame: [0.0, 0.0, 100.0, 100.0], outside: 0, whole: true, truncated: false, unknown_page: false };
        let frame = base.frame;
        // The app: the text area (6) now says "Hello"; the field (4) lost focus.
        let mut after = before.clone();
        after.children[0].children[2].children[0].value = "Hello".into();
        after.children[0].children[1].focused = false;
        let subtree = |key: u32| {
            let mut path = Vec::new();
            find(&after, &key, &mut path).then(|| path[path.len() - 1].clone())
        };
        let good_read = |anchor: &Anchor<u32>, _: usize| subtree(anchor.key);
        let good_state = |key: &u32| subtree(*key).map(|n| (n.enabled, n.focused));
        let no_probe = |_: &u32| None;
        let merged = merged_read_with(&base, &1, frame, &[6], no_probe, good_read, good_state).expect("a good merge");
        let mut refs = Refs::default();
        let (old, _) = render(&before, &mut refs, 100);
        let (full, _) = render(&after, &mut refs, 100);
        let (again, _) = render(&merged, &mut refs, 100);
        let full_diff = diff(&old, &full, false, false, Show::default()).unwrap();
        assert_eq!(diff(&old, &again, false, false, Show::default()).unwrap(), full_diff, "the merge reports what a full read does");
        assert!(full_diff.contains("Hello") && full_diff.contains("textfield"), "{full_diff}");
        // Unsure: each falls back.
        let role_changed = |anchor: &Anchor<u32>, _: usize| subtree(anchor.key).map(|n| Node { role: "AXGroup".into(), ..n });
        assert!(merged_read_with(&base, &1, frame, &[6], no_probe, role_changed, good_state).is_none(), "a role change");
        let cut = |_: &Anchor<u32>, _: usize| None;
        assert!(merged_read_with(&base, &1, frame, &[6], no_probe, cut, good_state).is_none(), "a subtree read cut by the deadline or a stop");
        let failed_state = |_: &u32| None;
        assert!(merged_read_with(&base, &1, frame, &[6], no_probe, good_read, failed_state).is_none(), "a failed state refresh");
        assert!(merged_read_with(&base, &2, frame, &[6], no_probe, good_read, good_state).is_none(), "another window");
        assert!(merged_read_with(&base, &1, [0.0, 0.0, 120.0, 100.0], &[6], no_probe, good_read, good_state).is_none(), "a moved or resized frame");
        let outside = |anchor: &Anchor<u32>, _: usize| subtree(anchor.key).map(|n| Node { frame: Some([500.0, 500.0, 10.0, 10.0]), ..n });
        assert!(merged_read_with(&base, &1, frame, &[6], no_probe, outside, good_state).is_none(), "a subtree that left the window");
    }

    /// A read cut by its element budget keeps its tree: an edit inside the part it read merges
    /// (and stays marked truncated); one past it, which the tree never held, is a full read.
    #[test]
    fn budget_cut_read_still_merges() {
        let rows = |n: u32| (100..100 + n).map(|i| node(i, "AXStaticText", "row", vec![])).collect::<Vec<_>>();
        // The read stopped after 20 of the list's rows; the field (4) was read.
        let before = node(1, "AXWindow", "Big", vec![node(2, "AXGroup", "", vec![node(4, "AXTextField", "Name", vec![])]), node(3, "AXList", "", rows(20))]);
        let base = Baseline { root: before, window: 1, frame: [0.0, 0.0, 100.0, 100.0], outside: 0, whole: false, truncated: true, unknown_page: false };
        let typed = Node { value: "Ada".into(), ..node(4, "AXTextField", "Name", vec![]) };
        let read = |anchor: &Anchor<u32>, _: usize| (anchor.key == 4).then(|| typed.clone());
        let merged = merged_read_with(&base, &1, base.frame, &[4], |_: &u32| None, read, |_: &u32| Some((true, false))).expect("merged inside the part read");
        assert_eq!(merged.children[0].children[0].value, "Ada");
        assert_eq!(size(&merged), size(&base.root), "nothing past the cut was read");
        assert!(merged_read_with(&base, &1, base.frame, &[500], |_: &u32| None, read, |_: &u32| Some((true, false))).is_none(), "a row past the cut: a full read");
    }

    #[test]
    fn hidden_and_offscreen_nodes_get_no_state_refresh() {
        let mut tree = window();
        tree.frame = Some([0.0, 0.0, 100.0, 100.0]);
        let disabled = |key: u32, frame: [f64; 4]| Node { enabled: false, frame: Some(frame), ..node(key, "AXButton", "b", vec![]) };
        let mut hidden = disabled(20, [5.0, 5.0, 0.0, 0.0]);
        hidden.children.push(Node { focused: true, ..node(21, "AXTextField", "", vec![]) });
        tree.children[0].children.extend([hidden, disabled(22, [500.0, 5.0, 10.0, 10.0]), disabled(23, [5.0, 5.0, 10.0, 10.0])]);
        assert_eq!(anchors(&tree, &[8]).unwrap().refresh, vec![23], "only the shown one is read again");
    }

    #[test]
    fn a_merge_with_nowhere_to_go_fails() {
        assert!(merge(&window(), vec![node(99, "AXButton", "x", vec![])], &[]).is_none());
        assert_eq!(size(&window()), 8);
    }

    /// window 1 > 5 scroll areas of 600 rows each (the 7th row of each edited when `edited`).
    fn rows_tree(edited: bool) -> Node<u32> {
        let rows = |group: u32| (0..600).map(|i| node(group * 1000 + i, "AXStaticText", &if edited && i == 7 { format!("edited {i}") } else { format!("row {group} {i}") }, vec![])).collect::<Vec<_>>();
        node(1, "AXWindow", "Big", (2..7).map(|g| node(g, "AXScrollArea", "", rows(g))).collect())
    }

    /// A merge into a big tree reports what a full read does, and its work grows with the tree,
    /// not with tree × subtrees: counted key hashes and comparisons, no clock.
    #[test]
    fn three_thousand_rows_merge_matches_a_full_diff_in_linear_work() {
        use std::{cell::Cell, hash::Hasher};
        thread_local!(static TOUCHED: Cell<usize> = const { Cell::new(0) });
        #[derive(Clone, Debug, Default)]
        struct Counted(u32);
        impl PartialEq for Counted {
            fn eq(&self, other: &Self) -> bool {
                TOUCHED.with(|t| t.set(t.get() + 1));
                self.0 == other.0
            }
        }
        impl Eq for Counted {}
        impl Hash for Counted {
            fn hash<H: Hasher>(&self, state: &mut H) {
                TOUCHED.with(|t| t.set(t.get() + 1));
                self.0.hash(state);
            }
        }
        fn counted(node: &Node<u32>) -> Node<Counted> {
            Node { key: Counted(node.key), role: node.role.clone(), title: node.title.clone(), enabled: node.enabled, children: node.children.iter().map(counted).collect(), ..Default::default() }
        }
        let (before, after) = (rows_tree(false), rows_tree(true));
        let nodes = size(&before);
        assert!(nodes > 3000);
        // Five fresh subtrees and as many state refreshes, keyed deep in the tree.
        let fresh: Vec<Node<Counted>> = after.children.iter().map(counted).collect();
        let states: Vec<(Counted, bool, bool)> = (2..7).map(|g| (Counted(g * 1000 + 599), true, false)).collect();
        let base = counted(&before);
        TOUCHED.with(|t| t.set(0));
        let merged = merge(&base, fresh, &states).unwrap();
        let touched = TOUCHED.with(Cell::get);
        assert!(touched <= 3 * nodes, "{touched} key operations for {nodes} nodes");
        assert_eq!(size(&merged), nodes);
        // The diff of the merged tree is the full read's.
        let mut refs = Refs::default();
        let (old, _) = render(&before, &mut refs, 4000);
        let (new, _) = render(&after, &mut refs, 4000);
        let full = diff(&old, &new, false, false, Show::default()).unwrap();
        assert_eq!(full.lines().filter(|l| l.starts_with("~ ")).count(), 5, "{full}");
        let merged_u32 = merge(&before, after.children.clone(), &[]).unwrap();
        let (again, _) = render(&merged_u32, &mut refs, 4000);
        assert_eq!(diff(&old, &again, false, false, Show::default()).unwrap(), full, "the merged read reports what the full read does");
    }

    /// A big baseline still takes the fast path: the subtree reads are budgeted by their own
    /// size plus room to grow (`subtree_budget`), not by what the whole tree leaves of the full
    /// read's budget (1600 - 1500 here, which a list growing by 150 rows overran).
    #[test]
    fn a_fifteen_hundred_node_baseline_still_merges() {
        let rows = |from: u32, n: u32| (from..from + n).map(|i| node(i, "AXStaticText", "row", vec![])).collect::<Vec<_>>();
        let before = node(1, "AXWindow", "Big", vec![node(2, "AXGroup", "", rows(10_000, 1488)), node(3, "AXList", "", rows(20_000, 10))]);
        assert_eq!(size(&before), 1501);
        let grown = node(3, "AXList", "", rows(20_000, 160));
        let base = Baseline { root: before, window: 1, frame: [0.0, 0.0, 100.0, 100.0], outside: 0, whole: true, truncated: false, unknown_page: false };
        // The read honours the budget it is given, as `Limits::nodes` does.
        let read = |anchor: &Anchor<u32>, anchored: usize| (anchor.key == 3 && size(&grown) <= subtree_budget(anchored)).then(|| grown.clone());
        let merged = merged_read_with(&base, &1, base.frame, &[3], |_: &u32| None, read, |_: &u32| Some((true, false))).expect("merged, not a full read");
        assert_eq!(size(&merged), 1651);
    }

    /// Timings for a 3000-row tree (`cargo test --lib three_thousand_rows_bench -- --ignored
    /// --nocapture`): a benchmark, so it asserts nothing about time.
    #[test]
    #[ignore]
    fn three_thousand_rows_bench() {
        let (before, after) = (rows_tree(false), rows_tree(true));
        let mut refs = Refs::default();
        let (old, _) = render(&before, &mut refs, 4000);
        let started = std::time::Instant::now();
        let (new, _) = render(&after, &mut refs, 4000);
        let full = diff(&old, &new, false, false, Show::default()).unwrap();
        let full_time = started.elapsed();
        let started = std::time::Instant::now();
        let merged = merge(&before, after.children.clone(), &[]).unwrap();
        let (again, _) = render(&merged, &mut refs, 4000);
        let merged_diff = diff(&old, &again, false, false, Show::default()).unwrap();
        let merge_time = started.elapsed();
        assert_eq!(merged_diff, full);
        println!("3000-row tree: full diff {full_time:?}, merge of 5 subtrees + diff {merge_time:?}");
    }
}
