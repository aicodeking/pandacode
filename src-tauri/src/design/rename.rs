//! Renaming an artboard. One journaled transaction (the delete transaction plus the new
//! file) publishes the board under its new name, moves its canvas placement and rewrites
//! the `artboard` of every comment on it, then removes the old name. A crash part way
//! rolls forward from the journal; a conflict rolls every file back.
use crate::checkout::FileKey;
use std::path::Path;
use super::{artboard_name, epoch_ms, Artboard, COMMENTS, DIR, MAX_ARTBOARD, Result};
use super::artboards::{
    artboard_revision, check_artboard_html, live_artboard_names,
};
use super::board_write::BoardWriteGuard;
use super::canvas::{
    canonicalize_canvas_keys, canvas_for_write_in, check_canvas_within, encode_canvas,
    prune_stale_placements, CanvasState, MAX_STORED_PLACEMENTS,
};
use super::comments::{
    check_comments, comments_snapshot_from, COMMENTS_CORRUPT_REFUSAL, COMMENTS_SKIPPED_REFUSAL,
    Comment,
};
use super::file_io::{checked_read_metadata, read_stable_bytes};
use super::fs::{
    artboard_file_revision, artboard_file_revision_at, design_dir_for_write,
    sweep_stale_leftovers, DesignDir, WriteError,
};
use super::provenance;
use super::revision_cache::remember_revision;
#[cfg(test)]
use crate::checkout::with_checkout_lock;

/// The board changed (or went away) since the Studio read the revision it sent.
pub(super) const RENAME_CHANGED: &str =
    "Artboard conflict: it changed since this rename began. Reload before renaming.";

#[cfg(test)]
pub(super) fn rename(
    root: &Path,
    name: &str,
    new_name: &str,
    expected_modified: u64,
) -> Result<Artboard> {
    with_checkout_lock(root, || {
        rename_unlocked(root, name, new_name, expected_modified)
    })
}

/// Renames the exact stored board `name` to `new_name`; the caller holds the checkout lock.
pub(super) fn rename_unlocked(
    root: &Path,
    name: &str,
    new_name: &str,
    expected_modified: u64,
) -> Result<Artboard> {
    rename_with_writer(
        root,
        name,
        new_name,
        expected_modified,
        |dir, file, bytes| dir.write_atomic_reporting(file, bytes, None),
    )
}

/// [`rename_unlocked`] publishing each file through `writer`, so tests can fail a write.
pub(super) fn rename_with_writer(
    root: &Path,
    name: &str,
    new_name: &str,
    expected_modified: u64,
    mut writer: impl FnMut(&DesignDir, &str, &[u8]) -> std::result::Result<(), WriteError>,
) -> Result<Artboard> {
    let name = artboard_name(name)?;
    let new_name = artboard_name(new_name)?;
    let dir = design_dir_for_write(root, false)?.ok_or("There are no artboards yet.")?;
    sweep_stale_leftovers(&dir);
    if !live_artboard_names(&dir)?.contains(&name) {
        return Err(RENAME_CHANGED.into());
    }
    check_new_name(&dir, &name, &new_name)?;
    let (html, board_revision) = read_for_rename(&dir, &name, expected_modified)?;
    let comments = renamed_comments(&dir, &name, &new_name)?;
    let (canvas, canvas_warning) = canvas_for_write_in(Some(&dir))?;
    // An unreadable canvas.json is kept as it is, as a delete keeps it: rewriting it would
    // drop every other board's owning thread. The renamed board is then simply unplaced.
    let canvas = match canvas_warning {
        Some(_) => None,
        None => renamed_canvas(&dir, canvas, &name, &new_name)?,
    };
    let mut updates = Vec::new();
    if let Some(canvas) = &canvas {
        updates.push(("canvas.json", encode_canvas(canvas)?));
    }
    if let Some(comments) = &comments {
        updates.push((COMMENTS, check_comments(comments, &dir.checkout_root)?));
    }
    let transaction =
        dir.begin_rename_transaction(&name, board_revision, (&new_name, &html), &updates)?;
    let (destination_key, modified) = dir.run_rename_transaction(transaction, || {
        writer(&dir, &new_name, html.as_bytes()).map_err(|error| {
            BoardWriteGuard::Absent(None).publication_error(&dir, &new_name, error).message
        })?;
        updates
            .iter()
            .try_for_each(|(file, text)| writer(&dir, file, text.as_bytes()).map_err(String::from))
    })?;
    // The response and comment Undo both use the verified file, even if another
    // editor replaces the destination immediately after commit.
    provenance::record_rename(
        &dir.checkout_root,
        (&name, board_revision),
        (&new_name, destination_key),
    );
    let size = destination_key.len;
    let revision = artboard_file_revision_at(html.as_bytes(), size, modified, Some(destination_key));
    remember_revision(Some(destination_key), revision);
    Ok(Artboard {
        path: format!("{DIR}/{new_name}"),
        placement: canvas.and_then(|mut canvas| canvas.boards.remove(&new_name)),
        name: new_name,
        size,
        modified: artboard_revision(&dir, revision),
        error: None,
        edited_at: epoch_ms(modified),
    })
}

/// Refuses a `new_name` that is the same board, or that any directory entry already holds
/// in any letter case: a case-insensitive volume would publish over that file, and a
/// case-sensitive one would leave two boards the Studio cannot tell apart.
fn check_new_name(dir: &DesignDir, name: &str, new_name: &str) -> Result<()> {
    if new_name == name {
        return Err(format!("The artboard is already named {name}."));
    }
    if new_name.eq_ignore_ascii_case(name) {
        return Err(
            "Artboard names that differ only in letter case clash on some disks. Choose a \
             different name."
                .into(),
        );
    }
    let taken = dir
        .names()?
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(new_name))
        || dir.stat_file(new_name)?.is_some();
    if taken {
        return Err(format!(
            "Artboard conflict: an artboard named {new_name} already exists. Choose a new name."
        ));
    }
    Ok(())
}

/// The board's text and file identity, from one read that must match `expected` (the
/// revision the Studio showed). The identity binds the transaction to this exact file.
fn read_for_rename(dir: &DesignDir, name: &str, expected: u64) -> Result<(String, FileKey)> {
    let file = dir.open_file(name)?.ok_or(RENAME_CHANGED)?;
    let metadata = checked_read_metadata(&file)?;
    let bytes = read_stable_bytes(&file, name, MAX_ARTBOARD, &metadata)?;
    let key = FileKey::of(&file, &metadata)?.ok_or("Artboard identity is unavailable.")?;
    let revision = artboard_revision(dir, artboard_file_revision(&bytes, &metadata, Some(key))?);
    if revision != expected {
        return Err(RENAME_CHANGED.into());
    }
    if dir.stat_entry(name)?.and_then(|stat| stat.key) != Some(key) {
        return Err(RENAME_CHANGED.into());
    }
    let html = String::from_utf8(bytes).map_err(|_| "Design files must be UTF-8 text.")?;
    check_artboard_html(&html, MAX_ARTBOARD as usize)?;
    Ok((html, key))
}

/// Every comment with pins on `name` moved to `new_name`, or `None` when none needs to
/// change. Refused over an unreadable or partly skipped `comments.json`, whose pins on the
/// board could not be moved, or if unrelated pins already refer to the destination.
fn renamed_comments(dir: &DesignDir, name: &str, new_name: &str) -> Result<Option<Vec<Comment>>> {
    let snapshot = comments_snapshot_from(dir.open_file(COMMENTS)?, &dir.checkout_root)?;
    if snapshot.corrupt {
        return Err(COMMENTS_CORRUPT_REFUSAL.into());
    }
    if snapshot.warning.is_some() {
        return Err(COMMENTS_SKIPPED_REFUSAL.into());
    }
    if snapshot
        .comments
        .iter()
        .any(|comment| comment.artboard.eq_ignore_ascii_case(new_name))
    {
        return Err(format!(
            "Cannot rename to {new_name} while orphaned comments still use that name. \
             Delete them first or choose a different name."
        ));
    }
    let on_board = |comment: &Comment| artboard_name(&comment.artboard).as_deref() == Ok(name);
    if !snapshot.comments.iter().any(on_board) {
        return Ok(None);
    }
    Ok(Some(
        snapshot
            .comments
            .into_iter()
            .map(|comment| {
                if on_board(&comment) {
                    Comment {
                        artboard: new_name.to_owned(),
                        ..comment
                    }
                } else {
                    comment
                }
            })
            .collect(),
    ))
}

/// The canvas with the board's placement (thread owner, group, theme and width included)
/// under `new_name`, or `None` when nothing changes. A stale placement left under the new
/// name by a board deleted outside Design is dropped, so the board inherits none of it.
fn renamed_canvas(
    dir: &DesignDir,
    canvas: CanvasState,
    name: &str,
    new_name: &str,
) -> Result<Option<CanvasState>> {
    let before = encode_canvas(&canvas)?;
    let mut canvas = canvas;
    canonicalize_canvas_keys(dir, &mut canvas)?;
    canvas
        .boards
        .retain(|key, _| !key.eq_ignore_ascii_case(new_name));
    if let Some(placement) = canvas.boards.remove(name) {
        canvas.boards.insert(new_name.to_owned(), placement);
    }
    prune_stale_placements(dir, &mut canvas, Some(new_name))?;
    // The cap is the stored one, as for a delete: a rename never adds a placement.
    check_canvas_within(&canvas, MAX_STORED_PLACEMENTS)?;
    Ok((encode_canvas(&canvas)? != before).then_some(canvas))
}
