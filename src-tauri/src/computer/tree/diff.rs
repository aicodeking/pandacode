//! Line diffs between two reads of the same window.
use std::collections::HashMap;

use super::{Line, Show, MAX_CHARS};

/// A gone line as the diff sends it: its ref alone (the agent saw its text when it came), or
/// the whole line when it carries no ref.
fn removed(line: &Line) -> &str {
    let content = line.content();
    let reference = content.split(' ').next().unwrap_or_default();
    if reference.strip_prefix('e').and_then(|id| id.parse::<u32>().ok()) == Some(line.id) {
        reference
    } else {
        content
    }
}

/// What changed since `before`: `~` changed, `+` new, `-` gone (by ref only). Nodes that only moved (a
/// scroll) are counted, not listed. When `after` was cut by its line cap or element budget
/// (`capped`), the lines of `before` after the last one still present may only have fallen
/// past the cap: they are counted, not listed as gone. When `before` was a partial read
/// (`before_partial`: its deadline cut it), likewise the lines of `after` past the last one
/// it saw are counted, not listed as new: only nodes both reads saw are compared. None when
/// the diff would be about as long as the tree itself or longer than the tree text is ever
/// sent (then the caller sends the tree).
pub fn diff(before: &[Line], after: &[Line], capped: bool, before_partial: bool, show: Show) -> Option<String> {
    let old: HashMap<u32, &Line> = before.iter().map(|line| (line.id, line)).collect();
    let new: HashMap<u32, &Line> = after.iter().map(|line| (line.id, line)).collect();
    let mut out = String::new();
    let mut moved = 0;
    let seen = if before_partial { after.iter().rposition(|line| old.contains_key(&line.id)).map_or(0, |last| last + 1) } else { after.len() };
    for line in &after[..seen] {
        match old.get(&line.id) {
            Some(was) if was.text == line.text => {}
            Some(was) if was.content() == line.content() => moved += 1,
            Some(_) => out += &format!("~ {}\n", show.line(line)),
            None => out += &format!("+ {}\n", show.line(line)),
        }
    }
    let compared = if capped { before.iter().rposition(|line| new.contains_key(&line.id)).map_or(0, |last| last + 1) } else { before.len() };
    for line in before[..compared].iter().filter(|line| !new.contains_key(&line.id)) {
        out += &format!("- {}\n", removed(line));
    }
    let past = before[compared..].len();
    let unseen = after.len() - seen;
    if moved > 0 {
        out += &format!("({moved} nodes only moved, e.g. scrolled; their refs still work.)\n");
    }
    if past > 0 {
        out += &format!("({past} nodes past the cap were not compared; take a snapshot with full, query or window to see them.)\n");
    }
    if out.is_empty() && unseen == 0 {
        return Some("No changes.\n".into());
    }
    // Sized without actions, which are read only for the lines that are sent.
    let full: usize = after.iter().map(|line| line.depth + if show.frames { line.text.len() } else { line.content().len() } + 1).sum();
    if out.len() >= (full * 4 / 5).min(MAX_CHARS) {
        return None;
    }
    if unseen > 0 {
        out += &format!("(The last read was partial: only nodes both reads saw were compared; {unseen} nodes it did not reach were not. Take a snapshot with full to see them.)\n");
    }
    Some(out)
}
