//! The wall walk: the web areas a window screenshot would show, for `screenshot_allowed`.
use crate::computer::tree::{read_siblings, Budget, Side};

/// One element as the wall walk sees it: role, children, for a web area its URL (None when
/// it could not be read), and where it lies against the window (`tree::side`).
pub type WallNode<E> = (String, Vec<E>, Option<String>, Side);

/// The wall walk's bounds: elements left, and the stop check (a stop or its deadline).
struct WallBudget<'a> {
    left: usize,
    stopped: &'a dyn Fn() -> bool,
    cut: bool,
}
impl Budget for WallBudget<'_> {
    fn exhausted(&mut self) -> bool {
        self.cut |= self.left == 0 || (self.stopped)();
        self.cut
    }
    fn spend(&mut self) {
        self.left = self.left.saturating_sub(1);
    }
}

/// Breadth-first walk from `root` collecting the URLs of its web areas, for
/// `screenshot_allowed`. `read` gives an element in one go (None: it did not answer);
/// `budget` bounds the elements read (frame probes included); `stopped` (a stop or the walk's
/// deadline) ends it. An element wholly outside the window is not in the image: nothing
/// under it is checked, and the walk stays complete. Siblings are read as the tree read
/// reads them (`tree::read_siblings`): after `OFF_RUN` in a row past the window's far edge
/// the rest are skipped; after a run before its near edge the first one back in it is found
/// by bisecting. Returns the URLs and whether the walk was complete: every element and
/// web-area URL read, within the budget and before a stop. An extension URL found before
/// the cut still counts.
pub fn wall_walk<E>(root: E, budget: Option<usize>, stopped: &dyn Fn() -> bool, read: impl Fn(&E) -> Option<WallNode<E>>) -> (Vec<String>, bool) {
    let (mut urls, mut complete) = (Vec::new(), true);
    let mut walk = WallBudget { left: budget.unwrap_or(usize::MAX), stopped, cut: false };
    let mut queue = std::collections::VecDeque::from([vec![root]]);
    while let Some(siblings) = queue.pop_front() {
        let (nodes, _) = read_siblings(
            &siblings,
            &mut walk,
            |element, walk| {
                walk.spend();
                // An element that did not answer is kept (as None) and counted as in the window.
                Some(read(element).map_or((None, Side::In), |node| {
                    let at = node.3;
                    (Some(node), at)
                }))
            },
            |element| read(element).map_or(Side::In, |node| node.3),
        );
        let cut = walk.cut;
        for node in nodes {
            let Some((role, children, url, at)) = node else {
                complete = false;
                continue;
            };
            if at != Side::In {
                continue;
            }
            if role == "AXWebArea" {
                match url {
                    Some(url) => urls.push(url),
                    None => complete = false,
                }
            }
            if !children.is_empty() {
                queue.push_back(children);
            }
        }
        if cut {
            return (urls, false);
        }
    }
    (urls, complete)
}
