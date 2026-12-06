//! Board deletion: the board file, its placements and the comments pinned to it, under
//! one journal, plus the undo tokens that restore them.
use super::*;
use crate::checkout::FileKey;
use crate::design::board_restore::board_restore_token;
use crate::design::comments::{Comment, DeletedComment};
use crate::design::file_io::{checked_read_metadata, read_stable_bytes};
use crate::design::provenance;
use crate::design::MAX_ARTBOARD;

/// Drops the placement of the deleted board `name` and every hand-edited case variant of it
/// (`Home.html` for `home.html`), so none survives the delete. A variant that names another
/// board still on disk (a case-sensitive volume holding both spellings) keeps its
/// placement. Returns how many placements were removed.
fn remove_placements(canvas: &mut CanvasState, name: &str, live: &[String]) -> usize {
    let before = canvas.boards.len();
    canvas
        .boards
        .retain(|key, _| !(key == name || (key.eq_ignore_ascii_case(name) && !live.contains(key))));
    before - canvas.boards.len()
}

#[cfg(test)]
pub(in crate::design) fn delete(root: &Path, name: &str) -> Result<()> {
    with_checkout_lock(root, || delete_unlocked(root, name, None)).map(drop)
}
/// What a board delete removed, as `design_delete` returns it: the board's undo token and
/// every comment pinned to it that the delete removed, each with where it stood in
/// `comments.json` (`index`) and its own undo token. A client restores the board with
/// `design_write { restoreToken }` (owner and placement come back, see
/// [`crate::design::board_restore`]) and then each comment, in ascending `index` order, with
/// a comment Restore. Both kinds of token are signed with a per-process key, so they stop
/// working when PandaCode restarts.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeletedBoard {
    /// The exact stored filename that was deleted (not serialized: the client knows it).
    #[serde(skip)]
    pub name: String,
    pub restore_token: String,
    pub comments: Vec<DeletedComment>,
}

/// Deletes the exact stored filename, including a board whose contents are unreadable.
#[cfg(test)]
pub(in crate::design) fn delete_unlocked(
    root: &Path,
    name: &str,
    expected_modified: Option<u64>,
) -> Result<String> {
    delete_restorable_unlocked(root, name, expected_modified).map(|deleted| deleted.name)
}

/// Deletes the exact stored filename, including a board whose contents are unreadable, and
/// returns what the delete removed with its undo tokens ([`DeletedBoard`]).
pub(in crate::design) fn delete_restorable_unlocked(
    root: &Path,
    name: &str,
    expected_modified: Option<u64>,
) -> Result<DeletedBoard> {
    delete_board_with_writer(root, name, expected_modified, |dir, name, bytes| {
        dir.write_atomic(name, bytes)
    })
}

#[cfg(test)]
pub(in crate::design) fn delete_with_writer(
    root: &Path,
    name: &str,
    expected_modified: Option<u64>,
    writer: impl FnMut(&DesignDir, &str, &[u8]) -> Result<()>,
) -> Result<String> {
    delete_board_with_writer(root, name, expected_modified, writer).map(|deleted| deleted.name)
}

fn delete_board_with_writer(
    root: &Path,
    name: &str,
    expected_modified: Option<u64>,
    mut writer: impl FnMut(&DesignDir, &str, &[u8]) -> Result<()>,
) -> Result<DeletedBoard> {
    const CHANGED: &str = "Artboard changed since confirmation opened. Reload before deleting.";
    let name = artboard_name(name)?;
    let dir = design_dir_for_write(root, false)?.ok_or("There are no artboards yet.")?;
    sweep_stale_leftovers(&dir);
    let live = live_artboard_names(&dir)?;
    let missing = || {
        if expected_modified.is_some() {
            CHANGED.into()
        } else {
            format!("No artboard named {name}.")
        }
    };
    if !live.contains(&name) {
        return Err(missing());
    }
    let stat = dir.stat_file(&name)?.ok_or_else(missing)?;
    let board_revision = stat.key.ok_or("Artboard identity is unavailable.")?;
    if let Some(expected) = expected_modified {
        let current = match artboard_in(&dir, &name) {
            Ok(Some(board)) => board.modified,
            Ok(None) => return Err(missing()),
            Err(_) => unreadable_artboard_revision(&dir, &stat),
        };
        if current != expected
            || dir.stat_entry(&name)?.and_then(|stat| stat.key) != Some(board_revision)
        {
            return Err(CHANGED.into());
        }
    }
    let (mut canvas, canvas_warning) = canvas_for_write_in(Some(&dir))?;
    // A damaged comments.json never strands the artboard: an unreadable one reads as empty
    // and is kept for recovery (nothing is removed, so it is never rewritten), and one whose
    // read skipped entries is kept as it is too, so they are never erased (the deleted
    // board's pins stay until it is repaired). Link and filesystem failures still fail closed.
    let comments = comments_snapshot_from(dir.open_file(COMMENTS)?, &dir.checkout_root)?;
    let salvaged = comments.warning.is_some();
    let current_comments = comments.comments;
    let remaining: Vec<_> = current_comments
        .iter()
        .filter(|c| artboard_name(&c.artboard).as_deref() != Ok(name.as_str()))
        .cloned()
        .collect();
    // Validate and serialize every new state before touching any existing file. An
    // unreadable canvas.json is kept as it is (like a damaged comments.json): rewriting it
    // would drop every other board's owning thread.
    let mut updates = Vec::new();
    // The deleted board's own placement (owner included) as stored, for its undo token. An
    // unreadable canvas.json is kept unchanged, so there is no placement to restore.
    let mut placement = None;
    if canvas_warning.is_none() {
        canonicalize_canvas_keys(&dir, &mut canvas)?;
        placement = canvas.boards.get(&name).cloned();
        let removed = remove_placements(&mut canvas, &name, &live)
            + prune_stale_placements(&dir, &mut canvas, None)?;
        if removed > 0 {
            // Every placement is still validated, but the cap is the stored one: a delete
            // must succeed in a folder holding more than MAX_ARTBOARDS placed boards.
            check_canvas_within(&canvas, MAX_STORED_PLACEMENTS)?;
            // Same stored shape as `canvas_save`: no runtime-only `modified`/`checkoutId`.
            updates.push(("canvas.json", encode_canvas(&canvas)?));
        }
    }
    let removes_comments = !salvaged && remaining.len() != current_comments.len();
    if removes_comments {
        updates.push((COMMENTS, check_comments(&remaining, &dir.checkout_root)?));
    }
    let placement_token = board_restore_token(
        &dir.checkout_root, &dir.recovery_key, &name, placement.as_ref(),
    )?;
    let html = checked_deleted_html(&dir, &name, board_revision);
    let restore_token = provenance::bind_board_restore_token(
        &placement_token, board_revision, html.as_deref(),
    );
    let on_board = |c: &Comment| artboard_name(&c.artboard).as_deref() == Ok(name.as_str());
    let removed_comments: Vec<DeletedComment> = current_comments
        .into_iter()
        .enumerate()
        .filter(|(_, c)| removes_comments && on_board(c))
        .map(|(index, comment)| DeletedComment {
            restore_token: Some(provenance::restore_token_for_deleted_board(
                &dir.checkout_root, &comment, board_revision,
            )),
            index: Some(index),
            comment,
        })
        .collect();
    let transaction = dir.begin_delete_transaction(&name, board_revision, &updates)?;
    dir.run_transaction(transaction, || {
        updates
            .iter()
            .try_for_each(|(file, text)| writer(&dir, file, text.as_bytes()))
    })?;
    Ok(DeletedBoard {
        name,
        restore_token,
        comments: removed_comments,
    })
}

/// Unreadable boards can still be deleted, but only a readable snapshot of this exact
/// file can authorize pin restoration when the board is recreated.
fn checked_deleted_html(dir: &DesignDir, name: &str, deleted: FileKey) -> Option<Vec<u8>> {
    let file = dir.open_file(name).ok()??;
    let metadata = checked_read_metadata(&file).ok()?;
    if FileKey::of(&file, &metadata).ok().flatten() != Some(deleted) {
        return None;
    }
    read_stable_bytes(&file, name, MAX_ARTBOARD, &metadata).ok()
}
