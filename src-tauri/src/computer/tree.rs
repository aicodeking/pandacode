//! Compact accessibility tree: short refs that stay stable per session and app, pruning of
//! unlabeled containers and invisible nodes, and line diffs between reads. Pure; the
//! native reader fills `Node`s and keeps the element behind each key.
use std::{collections::HashMap, hash::Hash};

/// Output is cut here, with a note on how to narrow it.
pub const MAX_CHARS: usize = 12_000;
const MAX_LABEL: usize = 80;
const MAX_VALUE: usize = 120;
/// More refs than this before a read and the least recently seen fifth is let go
/// (`Refs::trim`); numbering continues, so an evicted ref fails instead of naming another element.
const MAX_REFS: usize = 5_000;
mod diff;
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
pub use diff::diff;

/// Containers that only add depth: their children are shown in their place.
const HOISTED: [&str; 9] = ["AXGroup", "AXUnknown", "AXSplitGroup", "AXLayoutArea", "AXLayoutItem", "AXScrollArea", "AXGenericElement", "AXList", "AXOutline"];

#[derive(Clone, Debug, Default)]
pub struct Node<K> {
    pub key: K,
    pub role: String,
    pub subrole: String,
    pub title: String,
    pub value: String,
    /// The value's full length when it was cut where it was read (a long text): shown, so a
    /// diff notices an edit past the part that is read.
    pub chars: Option<usize>,
    pub enabled: bool,
    pub focused: bool,
    /// x, y, width, height in window points (top-left origin), when the element has a frame.
    pub frame: Option<[f64; 4]>,
    /// The element belongs to another process a ref may not act on (`policy::ref_pid_allowed`).
    pub other_app: bool,
    pub children: Vec<Node<K>>,
}

/// Stable short refs (e1, e2…) for elements of one app in one session.
pub struct Refs<K> {
    ids: HashMap<K, u32>,
    /// Each ref's element and the read (`reads`) that last handed it out.
    keys: HashMap<u32, (K, u64)>,
    next: u32,
    /// Reads started (`trim`).
    reads: u64,
}
impl<K: Hash + Eq + Clone> Default for Refs<K> {
    fn default() -> Self {
        Self { ids: HashMap::new(), keys: HashMap::new(), next: 1, reads: 0 }
    }
}
impl<K: Hash + Eq + Clone> Refs<K> {
    pub fn id(&mut self, key: &K) -> u32 {
        if let Some(&id) = self.ids.get(key) {
            if let Some(entry) = self.keys.get_mut(&id) {
                entry.1 = self.reads;
            }
            return id;
        }
        let id = self.next;
        self.next += 1;
        self.ids.insert(key.clone(), id);
        self.keys.insert(id, (key.clone(), self.reads));
        id
    }
    /// Before a read: past `MAX_REFS`, lets the least recently seen fifth go (never during a
    /// read, so every ref a read hands out stays valid), so the refs of the last reads still
    /// resolve and the next diff stays a diff.
    pub fn trim(&mut self) {
        self.reads += 1;
        if self.ids.len() < MAX_REFS {
            return;
        }
        let mut seen: Vec<(u64, u32)> = self.keys.iter().map(|(id, (_, read))| (*read, *id)).collect();
        let cut = seen.len() / 5;
        seen.select_nth_unstable(cut);
        for (_, id) in &seen[..cut] {
            if let Some((key, _)) = self.keys.remove(id) {
                self.ids.remove(&key);
            }
        }
    }
    /// The element behind "e12" (or "12").
    pub fn key(&self, reference: &str) -> Option<&K> {
        parse_ref(reference).and_then(|id| self.keys.get(&id)).map(|(key, _)| key)
    }
}

pub fn parse_ref(reference: &str) -> Option<u32> {
    reference.trim().trim_start_matches('e').parse().ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub id: u32,
    pub depth: usize,
    pub text: String,
    /// `text[..content]` is the line without its frame: what diffs compare, so a scroll
    /// that only moves nodes does not resend them.
    pub content: usize,
}
impl Line {
    /// The line without its frame.
    pub fn content(&self) -> &str {
        self.text.get(..self.content).unwrap_or(&self.text)
    }
}

/// `text` with runs of whitespace as one space, trimmed, at most `max` characters and an
/// ellipsis marking a cut. Looks at no more than a bounded start of the text, so a
/// multi-megabyte value costs no more than a short one.
fn clip(text: &str, max: usize) -> String {
    let scan = max * 8 + 256;
    let mut out = String::new();
    let (mut count, mut space) = (0, false);
    for (index, c) in text.chars().enumerate() {
        if index == scan {
            return format!("{out}…");
        }
        if c.is_whitespace() {
            space = count > 0;
            continue;
        }
        for c in [' ', c].into_iter().skip(usize::from(!space)) {
            if count == max {
                return format!("{out}…");
            }
            out.push(c);
            count += 1;
        }
        space = false;
    }
    out
}
fn short(role: &str) -> String {
    role.trim_start_matches("AX").chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase()
}
/// App text in quotes, escaped so it cannot close the quote or forge a marker like [focused].
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if matches!(c, '"' | '\\' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Drops least-recently used entries until there is room for one more.
pub fn evict_oldest<K: Clone + Eq + Hash, V>(map: &mut HashMap<K, V>, cap: usize, used: impl Fn(&V) -> u64) {
    while map.len() >= cap.max(1) {
        let Some(oldest) = map.iter().min_by_key(|(_, v)| used(v)).map(|(k, _)| k.clone()) else { return };
        map.remove(&oldest);
    }
}

/// The line and where its frame starts.
fn describe<K>(node: &Node<K>, id: u32) -> (String, usize) {
    let mut text = format!("e{id} {}", short(&node.role));
    if !node.subrole.is_empty() {
        text += &format!(":{}", short(&node.subrole));
    }
    if !node.title.is_empty() {
        text += &format!(" {}", quote(&clip(&node.title, MAX_LABEL)));
    }
    // A password field shows its role and name only, never what it holds.
    let secure = crate::computer::actions::secure_field(&node.role, &node.subrole);
    if !secure && !node.value.is_empty() && node.value != node.title {
        text += &format!(" ={}", quote(&clip(&node.value, MAX_VALUE)));
    }
    if let Some(length) = node.chars.filter(|_| !secure) {
        text += &format!(" ({length} chars)");
    }
    if node.focused {
        text += " [focused]";
    }
    if !node.enabled {
        text += " [disabled]";
    }
    if node.other_app {
        text += " (other app)";
    }
    let content = text.len();
    if let Some([x, y, w, h]) = node.frame {
        text += &format!(" @{},{} {}x{}", x.round(), y.round(), w.round(), h.round());
    }
    (text, content)
}

fn invisible<K>(node: &Node<K>) -> bool {
    node.frame.is_some_and(|[_, _, w, h]| w < 1.0 || h < 1.0)
}
fn hoisted<K>(node: &Node<K>) -> bool {
    node.title.is_empty() && node.value.is_empty() && HOISTED.contains(&node.role.as_str())
}

/// Where an element lies against a `width`×`height` window (frames in window points): wholly
/// before its top or left edge, wholly past its bottom or right edge, or in it (or no frame).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    In,
    After,
}
pub fn side(frame: Option<[f64; 4]>, width: f64, height: f64) -> Side {
    match frame {
        Some([x, y, w, h]) if x + w <= 0.0 || y + h <= 0.0 => Side::Before,
        Some([x, y, _, _]) if x >= width || y >= height => Side::After,
        _ => Side::In,
    }
}

/// Siblings in a row wholly past one side of the window before the rest of that run is
/// skipped (`read_siblings`).
pub const OFF_RUN: usize = 32;

/// What bounds a walk of siblings: `exhausted` when no element may be read any more (it
/// records why), `spend` for one frame probe.
pub trait Budget {
    fn exhausted(&mut self) -> bool;
    fn spend(&mut self);
}

/// Each child in turn, until the limits run out; `read` returns the node and where it lies,
/// or None for a skipped child. After `OFF_RUN` siblings in a row past the window's far edge
/// the rest are skipped unread; after a run before its near edge (content
/// scrolled past) the first sibling not before it is found by `probe` (one frame read each,
/// galloping then bisecting, as siblings are laid out in order) and reading goes on there.
/// Returns the nodes and how many siblings were skipped unread.
pub fn read_siblings<B: Budget, C, N>(children: &[C], limits: &mut B, mut read: impl FnMut(&C, &mut B) -> Option<(N, Side)>, mut probe: impl FnMut(&C) -> Side) -> (Vec<N>, usize) {
    let mut skipped = 0;
    let mut out = Vec::new();
    let (mut run, mut length) = (Side::In, 0);
    let mut index = 0;
    while index < children.len() {
        if limits.exhausted() {
            break;
        }
        if let Some((node, at)) = read(&children[index], limits) {
            out.push(node);
            (run, length) = if at == run { (run, length + 1) } else { (at, 1) };
        }
        index += 1;
        if run == Side::In || length < OFF_RUN {
            continue;
        }
        let next = if run == Side::After { children.len() } else { first_not_before(children, index, limits, &mut probe) };
        skipped += next - index;
        (index, run, length) = (next, Side::In, 0);
    }
    (out, skipped)
}

/// The first index from `from` whose child is not before the window, given that the one
/// before `from` is: gallop forward, then bisect. Each probe counts against the budget.
fn first_not_before<B: Budget, C>(children: &[C], from: usize, limits: &mut B, probe: &mut impl FnMut(&C) -> Side) -> usize {
    let mut is_before = |index: usize, limits: &mut B| {
        limits.spend();
        !limits.exhausted() && probe(&children[index]) == Side::Before
    };
    let (mut low, mut high, mut step) = (from - 1, children.len(), 1);
    while low + step < children.len() {
        if !is_before(low + step, limits) {
            high = low + step;
            break;
        }
        low += step;
        step *= 2;
    }
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if is_before(middle, limits) {
            low = middle;
        } else {
            high = middle;
        }
    }
    high
}

/// Whether a frame (window points) lies entirely outside a `width`×`height` window.
pub fn outside([x, y, w, h]: [f64; 4], width: f64, height: f64) -> bool {
    x + w <= 0.0 || y + h <= 0.0 || x >= width || y >= height
}

/// Drops the subtrees whose frame lies entirely outside a `width`×`height` window (frames are
/// window points); returns how many elements went. The root and frameless nodes stay.
pub fn prune_outside<K>(node: &mut Node<K>, width: f64, height: f64) -> usize {
    fn size<K>(node: &Node<K>) -> usize {
        1 + node.children.iter().map(size).sum::<usize>()
    }
    let mut gone = 0;
    node.children.retain(|child| {
        let out = child.frame.is_some_and(|frame| outside(frame, width, height));
        if out {
            gone += size(child);
        }
        !out
    });
    gone + node.children.iter_mut().map(|child| prune_outside(child, width, height)).sum::<usize>()
}

/// Lines for the tree, assigning refs; at most `max` lines. Returns the lines and how many
/// shown nodes were left out by the cap.
#[cfg(test)]
pub fn render<K: Hash + Eq + Clone>(root: &Node<K>, refs: &mut Refs<K>, max: usize) -> (Vec<Line>, usize) {
    let (placed, dropped) = assign(root, refs, max);
    (lines(&placed), dropped)
}

/// A shown node with its ref and depth (`assign`), before its text is built (`lines`).
pub type Placed<'a, K> = (&'a Node<K>, u32, usize);

/// `render`'s first half: the shown nodes (at most `max`) with their refs; the second,
/// `lines`, needs no refs, so a caller holding a lock for `refs` builds the text after it.
pub fn assign<'a, K: Hash + Eq + Clone>(root: &'a Node<K>, refs: &mut Refs<K>, max: usize) -> (Vec<Placed<'a, K>>, usize) {
    fn walk<'a, K: Hash + Eq + Clone>(node: &'a Node<K>, depth: usize, refs: &mut Refs<K>, max: usize, out: &mut Vec<Placed<'a, K>>, dropped: &mut usize) {
        if invisible(node) {
            return;
        }
        let shown = depth == 0 || !hoisted(node);
        if shown {
            if out.len() >= max {
                *dropped += 1;
            } else {
                out.push((node, refs.id(&node.key), depth));
            }
        }
        for child in &node.children {
            walk(child, depth + usize::from(shown), refs, max, out, dropped);
        }
    }
    let (mut out, mut dropped) = (Vec::new(), 0);
    walk(root, 0, refs, max, &mut out, &mut dropped);
    (out, dropped)
}

/// The placed nodes as lines.
pub fn lines<K>(placed: &[Placed<K>]) -> Vec<Line> {
    placed
        .iter()
        .map(|&(node, id, depth)| {
            let (text, content) = describe(node, id);
            Line { id, depth, text, content }
        })
        .collect()
}

/// How lines are shown: frames (`@x,y wxh`) only when asked (they cost a quarter of the
/// tree's tokens and refs do not need them), and each line's AX actions when `actions`
/// gives them (called only for the lines that are sent).
#[derive(Clone, Copy, Default)]
pub struct Show<'a> {
    pub frames: bool,
    pub actions: Option<&'a dyn Fn(u32) -> String>,
}
impl Show<'_> {
    /// `line` as sent.
    pub fn line(&self, line: &Line) -> String {
        let mut out = if self.frames { line.text.clone() } else { line.content().to_string() };
        if let Some(actions) = self.actions {
            let names = actions(line.id);
            if !names.is_empty() {
                out += &format!(" actions:{names}");
            }
        }
        out
    }
}

/// `Show::actions` within a budget: `names` gives a line's action names, None when the app
/// did not answer in time; `over` says the time is spent (the budget's deadline or a stop).
/// From the first of either on, the remaining lines go without names and `note` says so.
pub struct ActionBudget<'a> {
    names: &'a dyn Fn(u32) -> Option<String>,
    over: &'a dyn Fn() -> bool,
    listed: std::cell::Cell<usize>,
    cut: std::cell::Cell<bool>,
}
impl<'a> ActionBudget<'a> {
    pub fn new(names: &'a dyn Fn(u32) -> Option<String>, over: &'a dyn Fn() -> bool) -> Self {
        Self { names, over, listed: Default::default(), cut: Default::default() }
    }
    /// Line `id`'s names, or nothing once the budget is spent.
    pub fn get(&self, id: u32) -> String {
        if self.cut.get() || (self.over)() {
            self.cut.set(true);
            return String::new();
        }
        match (self.names)(id) {
            Some(names) => {
                self.listed.set(self.listed.get() + 1);
                names
            }
            None => {
                self.cut.set(true);
                String::new()
            }
        }
    }
    /// The one-line note when lines went without names.
    pub fn note(&self) -> Option<String> {
        self.cut.get().then(|| format!("actions: listed for the first {} lines only (the app answered slowly or the call was stopped); take a narrower snapshot (query, roles or root) for the rest.\n", self.listed.get()))
    }
}

/// The tree as text, one space of indent per level, cut at `MAX_CHARS`.
pub fn text(lines: &[Line], dropped: usize, show: Show) -> String {
    let mut out = String::new();
    let mut cut = 0;
    for (index, line) in lines.iter().enumerate() {
        let row = format!("{}{}\n", " ".repeat(line.depth), show.line(line));
        if out.len() + row.len() > MAX_CHARS {
            cut = lines.len() - index;
            break;
        }
        out += &row;
    }
    // Past the text cap a bigger line cap would not help; past the line cap it would.
    if cut > 0 {
        out += &format!("… {} more nodes not shown; pass query or window.\n", cut + dropped);
    } else if dropped > 0 {
        out += &format!("… {dropped} more nodes not shown; pass query or window, or raise maxNodes.\n");
    }
    out
}

/// Only lines containing `query` (case-insensitive), flat.
pub fn filter(lines: &[Line], query: &str) -> Vec<Line> {
    let query = query.to_lowercase();
    lines.iter().filter(|line| line.text.to_lowercase().contains(&query)).map(|line| Line { depth: 0, ..line.clone() }).collect()
}

/// Only lines of the given roles (or subroles), flat: "button", "AXButton", "textfield" or
/// "searchfield" (a subrole), any case.
pub fn filter_roles(lines: &[Line], roles: &[String]) -> Vec<Line> {
    let wanted: Vec<String> = roles.iter().map(|role| short(role.trim())).collect();
    lines
        .iter()
        .filter(|line| {
            let role = line.text.split(' ').nth(1).unwrap_or_default();
            role.split(':').any(|part| wanted.iter().any(|w| w == part))
        })
        .map(|line| Line { depth: 0, ..line.clone() })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The tree as it was shown before frames became opt-in.
    const FRAMES: Show = Show { frames: true, actions: None };

    fn node(key: &str, role: &str, title: &str, children: Vec<Node<String>>) -> Node<String> {
        Node { key: key.into(), role: role.into(), title: title.into(), enabled: true, frame: Some([0.0, 0.0, 10.0, 10.0]), children, ..Default::default() }
    }
    fn window(extra: Vec<Node<String>>) -> Node<String> {
        let mut kids = vec![node("g", "AXGroup", "", vec![node("save", "AXButton", "Save", vec![]), node("name", "AXTextField", "Name", vec![])])];
        kids.extend(extra);
        node("w", "AXWindow", "Doc", kids)
    }

    #[test]
    fn refs_are_stable_and_containers_hoisted() {
        let mut refs = Refs::default();
        let (lines, dropped) = render(&window(vec![]), &mut refs, 100);
        assert_eq!(dropped, 0);
        let texts: Vec<_> = lines.iter().map(|l| (l.depth, l.text.as_str())).collect();
        assert_eq!(texts, [(0, "e1 window \"Doc\" @0,0 10x10"), (1, "e2 button \"Save\" @0,0 10x10"), (1, "e3 textfield \"Name\" @0,0 10x10")]);
        let mut tree = window(vec![node("ok", "AXButton", "OK", vec![])]);
        tree.children.reverse();
        let (again, _) = render(&tree, &mut refs, 100);
        let save = again.iter().find(|l| l.text.contains("Save")).unwrap();
        assert_eq!(save.id, 2, "same element keeps its ref");
        assert!(again.iter().any(|l| l.text.starts_with("e4 button \"OK\"")));
        assert_eq!(refs.key("e3"), Some(&"name".to_string()));
        assert_eq!(refs.key("3"), Some(&"name".to_string()));
        assert_eq!(refs.key("e99"), None);
        assert_eq!(refs.key("x"), None);
    }

    #[test]
    fn invisible_nodes_and_caps() {
        let mut hidden = node("h", "AXButton", "Hidden", vec![node("inner", "AXButton", "Inner", vec![])]);
        hidden.frame = Some([5.0, 5.0, 0.0, 0.0]);
        let mut refs = Refs::default();
        let (lines, _) = render(&window(vec![hidden]), &mut refs, 100);
        assert!(lines.iter().all(|l| !l.text.contains("Hidden") && !l.text.contains("Inner")));
        let (lines, dropped) = render(&window(vec![]), &mut refs, 2);
        assert_eq!((lines.len(), dropped), (2, 1));
        assert!(text(&lines, dropped, FRAMES).contains("1 more nodes"));
        let long: Vec<_> = (0..2000).map(|id| Line { id, depth: 0, text: "x".repeat(20), content: 20 }).collect();
        let out = text(&long, 0, FRAMES);
        assert!(out.len() <= MAX_CHARS + 100 && out.contains("more nodes"), "{}", out.len());
        assert!(out.ends_with("pass query or window.\n"), "past the text cap, maxNodes would not help: {out:?}");
        assert!(text(&lines, dropped, FRAMES).ends_with("or raise maxNodes.\n"), "past the line cap it would");
        let nested = [Line { id: 1, depth: 0, text: "e1 window".into(), content: 9 }, Line { id: 2, depth: 2, text: "e2 button".into(), content: 9 }];
        assert_eq!(text(&nested, 0, FRAMES), "e1 window\n  e2 button\n", "one space per level");
    }

    #[test]
    fn password_fields_show_their_name_but_never_their_value() {
        let mut secret = node("p", "AXTextField", "Password", vec![]);
        secret.subrole = "AXSecureTextField".into();
        secret.value = "hunter2".into();
        secret.chars = Some(900);
        let mut other = node("q", "AXSecureTextField", "PIN", vec![]);
        other.value = "1234".into();
        let (lines, _) = render(&window(vec![secret, other]), &mut Refs::default(), 100);
        assert!(lines.iter().any(|l| l.text == "e4 textfield:securetextfield \"Password\" @0,0 10x10"), "{lines:?}");
        assert!(lines.iter().any(|l| l.text == "e5 securetextfield \"PIN\" @0,0 10x10"), "{lines:?}");
        assert!(lines.iter().all(|l| !l.text.contains("hunter2") && !l.text.contains("1234") && !l.text.contains("chars")));
    }

    #[test]
    fn a_long_value_shows_its_length_so_diffs_see_edits_past_the_cut() {
        let mut doc = node("d", "AXTextArea", "", vec![]);
        doc.value = "start of a long document…".into();
        doc.chars = Some(5000);
        let mut refs = Refs::default();
        let (before, _) = render(&window(vec![doc.clone()]), &mut refs, 100);
        assert!(before.iter().any(|l| l.text == "e4 textarea =\"start of a long document…\" (5000 chars) @0,0 10x10"), "{before:?}");
        doc.chars = Some(5001);
        let (after, _) = render(&window(vec![doc]), &mut refs, 100);
        assert!(diff(&before, &after, false, false, FRAMES).unwrap().contains("~ e4 textarea"), "an edit past the first 512 characters is a change");
    }

    #[test]
    fn values_states_and_query() {
        let mut field = node("f", "AXTextField", "To", vec![]);
        field.value = "a\nb".into();
        field.focused = true;
        field.enabled = false;
        field.subrole = "AXSearchField".into();
        let mut refs = Refs::default();
        let (lines, _) = render(&window(vec![field]), &mut refs, 100);
        assert!(lines.iter().any(|l| l.text == "e4 textfield:searchfield \"To\" =\"a b\" [focused] [disabled] @0,0 10x10"), "{lines:?}");
        let found = filter(&lines, "SAVE");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, 2);
        let fields = filter_roles(&lines, &["AXTextField".into()]);
        assert_eq!(fields.iter().map(|l| l.id).collect::<Vec<_>>(), [3, 4], "by role, any spelling");
        assert_eq!(filter_roles(&lines, &["SearchField".into()]).len(), 1, "by subrole");
        assert_eq!(filter_roles(&lines, &["button".into(), "window".into()]).len(), 2);
        assert!(filter_roles(&lines, &["slider".into()]).is_empty());
    }

    #[test]
    fn diffs_name_changes_and_fall_back_when_large() {
        let mut refs = Refs::default();
        let (before, _) = render(&window((0..20).map(|i| node(&format!("k{i}"), "AXStaticText", &format!("row {i}"), vec![])).collect()), &mut refs, 100);
        assert_eq!(diff(&before, &before, false, false, FRAMES).unwrap(), "No changes.\n");
        let mut tree = window((1..20).map(|i| node(&format!("k{i}"), "AXStaticText", &format!("row {i}"), vec![])).collect());
        tree.children[0].children[1].value = "hello".into();
        tree.children.push(node("new", "AXButton", "Send", vec![]));
        let (after, _) = render(&tree, &mut refs, 100);
        let out = diff(&before, &after, false, false, FRAMES).unwrap();
        assert!(out.contains("~ e3 textfield \"Name\" =\"hello\""), "{out}");
        assert!(out.contains("+ e24 button \"Send\""), "{out}");
        assert!(out.lines().any(|l| l == "- e4"), "a gone line is sent by its ref only: {out}");
        assert!(!out.contains("row 0"), "{out}");
        let unreffed = Line { id: 999, depth: 0, text: "statictext \"loose\"".into(), content: 18 };
        let gone = diff(&[before.clone(), vec![unreffed]].concat(), &before, false, false, FRAMES).unwrap();
        assert_eq!(gone, "- statictext \"loose\"\n", "a line without a ref keeps its text");
        let (other, _) = render(&node("w2", "AXWindow", "Other", vec![node("z", "AXButton", "Z", vec![])]), &mut refs, 100);
        assert!(diff(&before, &other, false, false, FRAMES).is_none(), "a new window is sent whole");
    }

    fn rows(count: usize, offset: f64, label: impl Fn(usize) -> String) -> Node<String> {
        let rows = (0..count).map(|i| Node { frame: Some([0.0, i as f64 * 20.0 - offset, 300.0, 20.0]), ..node(&format!("r{i}"), "AXStaticText", &label(i), vec![]) }).collect();
        node("w", "AXWindow", "List", rows)
    }

    #[test]
    fn a_scroll_is_one_line_not_the_whole_tree() {
        let mut refs = Refs::default();
        let (before, _) = render(&rows(400, 0.0, |i| format!("row {i}")), &mut refs, 500);
        let (after, _) = render(&rows(400, 120.0, |i| format!("row {i}")), &mut refs, 500);
        let out = diff(&before, &after, false, false, FRAMES).expect("a scroll is a diff");
        assert!(out.len() <= 400, "{} chars: {out}", out.len());
        assert!(out.contains("400 nodes only moved"), "{out}");
        let mut changed = rows(400, 120.0, |i| format!("row {i}"));
        changed.children[7].title = "edited".into();
        let (edited, _) = render(&changed, &mut refs, 500);
        let out = diff(&after, &edited, false, false, FRAMES).unwrap();
        assert!(out.starts_with("~ e9 statictext \"edited\" @0,20 300x20\n"), "a changed node shows its new frame: {out}");
    }

    #[test]
    fn diff_never_exceeds_what_the_tree_would_send() {
        let label = |tag: &'static str| move |i: usize| format!("{tag} {i} {}", "y".repeat(30));
        let mut refs = Refs::default();
        let (before, _) = render(&rows(600, 0.0, label("old")), &mut refs, 1000);
        let mut half = rows(600, 0.0, label("old"));
        for row in half.children.iter_mut().step_by(2) {
            row.title = row.title.replace("old", "new");
        }
        let (after, _) = render(&half, &mut refs, 1000);
        let full = text(&after, 0, FRAMES);
        assert!(full.len() <= MAX_CHARS + 100, "the full text is capped");
        assert!(diff(&before, &after, false, false, FRAMES).is_none(), "a diff longer than MAX_CHARS falls back to the tree");
    }

    #[test]
    fn elements_outside_the_window_are_pruned_and_counted() {
        let at = |key: &str, frame: [f64; 4], children| Node { frame: Some(frame), ..node(key, "AXButton", key, children) };
        let mut tree = window(vec![
            at("in", [10.0, 10.0, 20.0, 20.0], vec![at("below", [10.0, 900.0, 20.0, 20.0], vec![])]),
            at("edge", [-15.0, 5.0, 20.0, 20.0], vec![]),
            at("left", [-40.0, 5.0, 20.0, 20.0], vec![at("kid", [-40.0, 5.0, 5.0, 5.0], vec![])]),
            Node { frame: None, ..node("frameless", "AXButton", "frameless", vec![]) },
        ]);
        tree.frame = Some([0.0, 0.0, 400.0, 300.0]);
        assert_eq!(prune_outside(&mut tree, 400.0, 300.0), 3, "below, left and its child");
        let (lines, _) = render(&tree, &mut Refs::default(), 100);
        let names: Vec<_> = lines.iter().filter_map(|l| l.text.split('"').nth(1)).collect();
        assert_eq!(names, ["Doc", "Save", "Name", "in", "edge", "frameless"]);
    }

    #[test]
    fn clipping_matches_collapsed_whitespace_and_stays_bounded() {
        assert_eq!(clip("  abc \n def  ", 80), "abc def");
        assert_eq!(clip("abc def", 4), "abc …");
        assert_eq!(clip("abc def", 3), "abc…");
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("", 3), "");
        let (huge, blank) = ("word ".repeat(2_000_000), format!("x{}", " ".repeat(10_000_000)));
        // Shared CI runners are slow: 1 s still catches a scan that is not linear.
        let started = std::time::Instant::now();
        assert_eq!(clip(&huge, MAX_VALUE).chars().count(), MAX_VALUE + 1);
        assert_eq!(clip(&blank, MAX_VALUE), "x…", "a long run of spaces ends the scan too");
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "10 MB clipped in {:?}", started.elapsed());
        assert_eq!([side(Some([0.0, -30.0, 10.0, 20.0]), 100.0, 100.0), side(Some([0.0, 100.0, 10.0, 20.0]), 100.0, 100.0), side(Some([0.0, 90.0, 10.0, 20.0]), 100.0, 100.0), side(None, 100.0, 100.0)], [Side::Before, Side::After, Side::In, Side::In]);
    }

    #[test]
    fn ref_numbers_never_restart_and_recent_refs_survive_eviction() {
        let mut refs = Refs::default();
        refs.trim();
        for key in 0..MAX_REFS as u32 - 1 {
            refs.id(&key);
        }
        assert_eq!(refs.key("e1"), Some(&0));
        refs.trim();
        // The last read saw e1 and e2 again.
        refs.id(&0);
        refs.id(&1);
        refs.id(&u32::MAX);
        assert_eq!(refs.key(&format!("e{MAX_REFS}")), Some(&u32::MAX), "a read reaching the cap keeps every ref it handed out");
        refs.trim();
        assert_eq!(refs.ids.len(), MAX_REFS - MAX_REFS / 5, "the oldest fifth went");
        assert_eq!((refs.key("e1"), refs.key("e2")), (Some(&0), Some(&1)), "refs seen in the last read still resolve");
        assert_eq!(refs.key("e3"), None, "a stale ref fails instead of naming another element");
        let next = refs.id(&(u32::MAX - 1));
        assert_eq!(next, MAX_REFS as u32 + 1, "numbering continues after the eviction");
        assert_eq!(refs.id(&2), MAX_REFS as u32 + 2, "an evicted element gets a new number");
    }

    #[test]
    fn lru_eviction_keeps_other_entries() {
        let mut map: HashMap<(String, String), u64> = (0..4).map(|i| ((format!("s{i}"), "app".to_string()), 10 + i)).collect();
        map.insert(("s0".into(), "app".into()), 99);
        evict_oldest(&mut map, 4, |used| *used);
        assert_eq!(map.len(), 3);
        assert!(!map.contains_key(&("s1".to_string(), "app".to_string())), "least recently used goes");
        assert!(["s0", "s2", "s3"].iter().all(|s| map.contains_key(&(s.to_string(), "app".to_string()))));
    }

    #[test]
    fn app_text_cannot_forge_markers() {
        let mut field = node("f", "AX[Button]", "OK\" [focused] \"", vec![]);
        field.value = "a\\b]".into();
        let mut refs = Refs::default();
        let (lines, _) = render(&field, &mut refs, 10);
        assert_eq!(lines[0].text, r#"e1 button "OK\" \[focused\] \"" ="a\\b\]" @0,0 10x10"#);
    }

    #[test]
    fn frames_are_left_out_unless_asked_and_actions_follow_the_line() {
        let mut refs = Refs::default();
        let (lines, _) = render(&window(vec![]), &mut refs, 100);
        assert_eq!(text(&lines, 0, Show::default()), "e1 window \"Doc\"\n e2 button \"Save\"\n e3 textfield \"Name\"\n");
        let actions = |id: u32| if id == 2 { "Press,ShowMenu".to_string() } else { String::new() };
        let shown = text(&lines, 0, Show { frames: false, actions: Some(&actions) });
        assert!(shown.contains("e2 button \"Save\" actions:Press,ShowMenu\n") && shown.contains("e3 textfield \"Name\"\n"), "{shown}");
        // Enough unchanged rows that the diff is sent, not the tree.
        let filler: Vec<Line> = (10..40).map(|id| Line { id, depth: 1, text: format!("e{id} statictext \"row {id}\""), content: 22 }).collect();
        let before = [lines.clone(), filler.clone()].concat();
        let mut moved = before.clone();
        moved[1] = Line { text: "e2 button \"Save\" @5,5 10x10".into(), ..moved[1].clone() };
        moved[2] = Line { text: "e3 textfield \"Renamed\" @0,0 10x10".into(), content: 22, ..moved[2].clone() };
        let out = diff(&before, &moved, false, false, Show::default()).unwrap();
        assert!(out.contains("~ e3 textfield \"Renamed\"\n") && !out.contains('@'), "{out}");
        assert!(out.contains("(1 nodes only moved"), "the summaries still see frames: {out}");
    }

    #[test]
    fn a_partial_baseline_compares_only_what_both_reads_saw() {
        let line = |id: u32, title: &str| Line { id, depth: 0, text: format!("e{id} statictext \"{title}\""), content: 14 + title.len() + 2 };
        // Enough unchanged rows first that the diff is sent, not the tree.
        let filler: Vec<Line> = (10..40).map(|id| line(id, "same row")).collect();
        let before = [filler.clone(), vec![line(1, "a"), line(2, "b")]].concat();
        let after = [filler, vec![line(1, "a"), line(2, "edited"), line(3, "c"), line(4, "d")]].concat();
        let out = diff(&before, &after, false, true, Show::default()).unwrap();
        assert!(out.contains("~ e2 statictext \"edited\""), "{out}");
        assert!(!out.contains("+ "), "nodes the partial read did not reach are not new: {out}");
        assert!(out.contains("The last read was partial") && out.contains("2 nodes it did not reach"), "{out}");
        assert!(diff(&before, &after, false, false, Show::default()).unwrap().contains("+ e3"), "a whole baseline lists them");
    }

    #[test]
    fn actions_suffix_stops_at_the_deadline() {
        use std::cell::Cell;
        let (clock, calls) = (Cell::new(0u64), Cell::new(0));
        // Each call "takes" 50 ms on the fake clock; the budget is 200 ms.
        let names = |_: u32| {
            calls.set(calls.get() + 1);
            clock.set(clock.get() + 50);
            Some("Press".to_string())
        };
        let over = || clock.get() >= 200;
        let budget = ActionBudget::new(&names, &over);
        let actions = |id: u32| budget.get(id);
        let lines: Vec<Line> = (1..=400).map(|id| Line { id, depth: 0, text: format!("e{id} button"), content: 0 }).collect();
        let out = text(&lines, 0, Show { frames: true, actions: Some(&actions) });
        assert!(calls.get() <= 5, "{} calls", calls.get());
        assert!(clock.get() < 300, "the fake clock alone decides the stop");
        assert_eq!(out.lines().count(), 400, "every line is still sent");
        assert!(out.starts_with("e1 button actions:Press\n") && out.ends_with("e400 button\n"), "{out}");
        assert!(budget.note().unwrap().contains("first 4 lines"), "{:?}", budget.note());
        // A call the app did not answer ends the suffixes at once.
        let failing = |_: u32| None;
        let never = || false;
        let budget = ActionBudget::new(&failing, &never);
        assert_eq!((budget.get(1), budget.get(2)), (String::new(), String::new()));
        assert!(budget.note().unwrap().contains("first 0 lines"));
        assert!(ActionBudget::new(&|_| Some(String::new()), &never).note().is_none(), "no note when nothing was cut");
    }

    #[test]
    fn a_line_from_another_app_says_so() {
        let mut panel = node("p", "AXButton", "Open", vec![]);
        panel.other_app = true;
        let (lines, _) = render(&window(vec![panel]), &mut Refs::default(), 10);
        assert_eq!(text(&lines, 0, Show::default()), "e1 window \"Doc\"\n e2 button \"Save\"\n e3 textfield \"Name\"\n e4 button \"Open\" (other app)\n");
    }
}
