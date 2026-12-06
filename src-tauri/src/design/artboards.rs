//! Artboard list, read and revision-checked writes.
use crate::checkout::{recheck_live_checkout, FileKey};
use super::read_lock::with_design_read_lock;
use std::path::Path;
use super::{
    artboard_name, epoch_ms, Artboard, ArtboardSnapshot, DIR, MAX_ARTBOARD, MAX_ARTBOARDS, Result,
};
use super::canvas::{
    canonical_board_name, canonicalize_canvas_keys, canvas_for_write_in, plan_canvas_write,
    BoardPlacement, CanvasWrite,
};
use super::comments::{comments_snapshot_in, Comment};
use super::file_io::{checked_read_metadata, read_stable_bytes};
use super::fs::{
    artboard_file_revision, design_dir_for_write, fnv1a, js_revision, open_design_dir_read,
    sweep_stale_leftovers, DesignDir, DesignStat, WriteError, ARTBOARD_PUBLICATION_CONFLICT,
};
use super::placement::allocate_placement;
use super::provenance::{record_board_restore, verify_board_restore_binding};
use super::revision_cache::{cached_revision, remember_revision};
use super::system::system_read_in;
use super::board_restore::{verify_board_restore_token, BoardRestore};
use super::board_write::{persist_placed_artboard, write_artboard_restoring, BoardWriteGuard};
use super::transaction::LiveRevision;
#[cfg(test)]
use crate::checkout::with_checkout_lock;
#[cfg(test)]
use super::MAX_TOOL_ARTBOARD;

pub fn list(root: &Path) -> Result<Vec<Artboard>> {
    with_design_read_lock(root, || list_unlocked(root))
}

pub(crate) fn list_unlocked(root: &Path) -> Result<Vec<Artboard>> {
    list_reporting_overflow_unlocked(root).map(|(boards, _)| boards)
}

/// [`list`] with whether more than [`MAX_ARTBOARDS`] boards were found (the listing then
/// holds the first [`MAX_ARTBOARDS`] by name), for callers that surface
/// [`ARTBOARDS_OVERFLOW`].
#[cfg(test)]
pub fn list_with_overflow(root: &Path) -> Result<(Vec<Artboard>, bool)> {
    with_design_read_lock(root, || list_reporting_overflow_unlocked(root))
}

/// Reads artboards, overflow state, and readable comments under one checkout lock and one
/// pinned design folder so remote listings cannot split across a checkout or branch change.
pub fn list_with_overflow_and_comments(root: &Path) -> Result<(Vec<Artboard>, bool, Vec<Comment>)> {
    with_design_read_lock(root, || {
        let Some(dir) = open_design_dir_read(root)? else {
            return Ok((Vec::new(), false, Vec::new()));
        };
        let (boards, overflow) = list_in(&dir)?;
        // A broken comments file still lists the artboards.
        let comments = comments_snapshot_in(&dir)
            .map(|snapshot| snapshot.comments)
            .unwrap_or_default();
        Ok((boards, overflow, comments))
    })
}

/// Whether the pinned design folder holds more than [`MAX_ARTBOARDS`] artboards. Names are
/// listed and stat'ed only until the count passes the cap; no file content is read.
pub(super) fn has_overflow_artboards(dir: &DesignDir) -> Result<bool> {
    Ok(dir
        .names()?
        .into_iter()
        .filter(|name| artboard_name(name).as_deref() == Ok(name.as_str()))
        .filter(|name| dir.stat_file(name).ok().flatten().is_some())
        .take(MAX_ARTBOARDS + 1)
        .count()
        > MAX_ARTBOARDS)
}

/// Shown when the design folder holds more artboards than a listing returns.
pub(crate) const ARTBOARDS_OVERFLOW: &str =
    "Design folder has more than 100 artboards; showing the first 100.";

/// [`list_unlocked`], also reporting whether more than [`MAX_ARTBOARDS`] boards were found
/// (the listing then holds the first [`MAX_ARTBOARDS`] by name).
pub(crate) fn list_reporting_overflow_unlocked(root: &Path) -> Result<(Vec<Artboard>, bool)> {
    let Some(dir) = open_design_dir_read(root)? else {
        return Ok((Vec::new(), false));
    };
    list_in(&dir)
}

/// Keep the cached file-only revision portable across listings, then bind the public
/// artboard revision to the Git checkout that supplied the file.
pub(super) fn artboard_revision(dir: &DesignDir, file_revision: u64) -> u64 {
    if !dir.checkout_is_git {
        return file_revision;
    }
    js_revision(fnv1a(
        file_revision
            .to_le_bytes()
            .into_iter()
            .chain(dir.checkout_token.bytes()),
    ))
}

pub(super) fn unreadable_artboard_revision(dir: &DesignDir, stat: &DesignStat) -> u64 {
    js_revision(fnv1a(
        b"unreadable artboard"
            .iter()
            .copied()
            .chain(dir.checkout_token.bytes())
            .chain(stat.revision().to_le_bytes()),
    ))
}

/// Every live artboard with its revision, up to [`MAX_ARTBOARDS`] by name, and whether
/// more were found. A settled board whose identity and timestamps match a revision hashed
/// earlier is served from [`cached_revision`] without reading it.
pub(super) fn list_in(dir: &DesignDir) -> Result<(Vec<Artboard>, bool)> {
    let live = live_artboards(dir)?;
    let overflow = live.len() > MAX_ARTBOARDS;
    let mut boards = Vec::new();
    for (name, stat) in live.into_iter().take(MAX_ARTBOARDS) {
        if let Some(revision) = cached_revision(&stat) {
            boards.push(Artboard {
                path: format!("{DIR}/{name}"),
                size: stat.len(),
                name,
                modified: artboard_revision(dir, revision),
                placement: None,
                error: None,
                edited_at: epoch_ms(stat.modified),
            });
            continue;
        }
        match artboard_in(dir, &name) {
            Ok(Some(board)) => boards.push(board),
            Ok(None) => {}
            Err(error) => boards.push(Artboard {
                path: format!("{DIR}/{name}"),
                size: stat.len(),
                name,
                modified: unreadable_artboard_revision(dir, &stat),
                placement: None,
                error: Some(error),
                edited_at: epoch_ms(stat.modified),
            }),
        }
    }
    Ok((boards, overflow))
}

pub(super) fn live_artboard_names(dir: &DesignDir) -> Result<Vec<String>> {
    Ok(live_artboards(dir)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

pub(super) fn live_artboards(dir: &DesignDir) -> Result<Vec<(String, DesignStat)>> {
    let mut boards: Vec<_> = dir
        .names()?
        .into_iter()
        .filter(|name| artboard_name(name).as_deref() == Ok(name.as_str()))
        .filter_map(|name| dir.stat_file(&name).ok().flatten().map(|stat| (name, stat)))
        .collect();
    boards.sort_by(|(left, _), (right, _)| left.cmp(right));
    Ok(boards)
}

/// Reads and hashes one artboard, recording its revision for [`list_in`] once settled.
pub(super) fn artboard_in(dir: &DesignDir, name: &str) -> Result<Option<Artboard>> {
    artboard_with_key(dir, name).map(|board| board.map(|(board, _)| board))
}

fn artboard_with_key(dir: &DesignDir, name: &str) -> Result<Option<(Artboard, Option<FileKey>)>> {
    let Some(file) = dir.open_file(name)? else {
        return Ok(None);
    };
    let metadata = checked_read_metadata(&file)?;
    let bytes = read_stable_bytes(&file, name, MAX_ARTBOARD, &metadata)?;
    std::str::from_utf8(&bytes).map_err(|_| "Design files must be UTF-8 text.")?;
    let key = FileKey::of(&file, &metadata)?;
    let revision = artboard_file_revision(&bytes, &metadata, key)?;
    remember_revision(key, revision);
    Ok(Some((Artboard {
        name: name.into(),
        path: format!("{DIR}/{name}"),
        size: bytes.len() as u64,
        modified: artboard_revision(dir, revision),
        placement: None,
        error: None,
        edited_at: metadata.modified().ok().and_then(epoch_ms),
    }, key)))
}

/// Reads an artboard's bytes and checkout-bound revision from the same handle.
pub(super) fn artboard_snapshot_in(dir: &DesignDir, name: &str) -> Result<Option<(Vec<u8>, u64)>> {
    let Some(file) = dir.open_file(name)? else { return Ok(None) };
    let metadata = checked_read_metadata(&file)?;
    let bytes = read_stable_bytes(&file, name, MAX_ARTBOARD, &metadata)?;
    let key = FileKey::of(&file, &metadata)?;
    let revision = artboard_file_revision(&bytes, &metadata, key)?;
    Ok(Some((bytes, artboard_revision(dir, revision))))
}

#[cfg(test)]
pub fn read(root: &Path, name: &str) -> Result<String> {
    with_design_read_lock(root, || {
        let dir = open_design_dir_read(root)?.ok_or("There are no artboards yet.")?;
        let name = resolve_snapshot_name(&dir, name, name.trim().ends_with(".html"))?;
        dir.read_bounded(&name, MAX_ARTBOARD)?
            .ok_or_else(|| format!("No artboard named {name}."))
    })
}

/// The stored spelling of a requested board for reads, from the pinned design directory:
/// the exact file name wins, else an ASCII case-insensitive match among its artboards.
/// Listing the directory makes the answer the same on case-sensitive volumes (Linux),
/// where opening the requested spelling would miss `home.html` for `Home`.
pub(super) fn resolve_board_name(dir: &DesignDir, requested: &str) -> Result<String> {
    canonical_board_name(Some(dir), &artboard_name(requested)?)
}

/// [`resolve_board_name`] in `root`'s design folder; with no folder the name is only
/// normalized. The caller holds the checkout lock.
#[cfg(test)]
pub(crate) fn resolve_board_name_in(root: &Path, requested: &str) -> Result<String> {
    match open_design_dir_read(root)? {
        Some(dir) => resolve_board_name(&dir, requested),
        None => artboard_name(requested),
    }
}

/// Resolves `requested` in `root`'s design folder; when `exact` is true (e.g., an explicit
/// `.html` filename), requires an exact directory entry match, like [`read`].
pub(crate) fn resolve_board_name_matching_in(
    root: &Path,
    requested: &str,
    exact: bool,
) -> Result<String> {
    match open_design_dir_read(root)? {
        Some(dir) => resolve_snapshot_name(&dir, requested, exact),
        None if exact => Err(format!("No artboard named {}.", artboard_name(requested)?)),
        None => artboard_name(requested),
    }
}

pub(super) fn resolve_snapshot_name(dir: &DesignDir, name: &str, exact: bool) -> Result<String> {
    if !exact {
        return resolve_board_name(dir, name);
    }
    let name = artboard_name(name)?;
    if !dir.names()?.contains(&name) {
        return Err(format!("No artboard named {name}."));
    }
    Ok(name)
}

/// [`read`]'s board (same name matching) as one snapshot, with its revision and checkout,
/// so a paged reader can tell when the file changed between pages.
pub fn read_paged_snapshot(root: &Path, name: &str) -> Result<ArtboardSnapshot> {
    read_snapshot_matching(root, name, name.trim().ends_with(".html"))
}

pub fn read_snapshot(root: &Path, name: &str) -> Result<ArtboardSnapshot> {
    read_snapshot_matching(root, name, false)
}

pub(super) fn read_snapshot_matching(
    root: &Path,
    name: &str,
    exact: bool,
) -> Result<ArtboardSnapshot> {
    with_design_read_lock(root, || {
        let dir = open_design_dir_read(root)?.ok_or("There are no artboards yet.")?;
        let name = resolve_snapshot_name(&dir, name, exact)?;
        let (bytes, modified) = artboard_snapshot_in(&dir, &name)?
            .ok_or_else(|| format!("No artboard named {name}."))?;
        let html = String::from_utf8(bytes).map_err(|_| "Design files must be UTF-8 text.")?;
        Ok(ArtboardSnapshot {
            name,
            size: html.len() as u64,
            html,
            modified,
            checkout_id: Some(dir.checkout_token.clone()),
        })
    })
}

#[cfg(test)]
pub(super) fn read_unlocked(root: &Path, name: &str) -> Result<String> {
    read_named_unlocked(root, name).map(|(_, html)| html)
}

/// Reads a board by its stored spelling ([`resolve_board_name`]); returns that name too.
pub(super) fn read_named_unlocked(root: &Path, name: &str) -> Result<(String, String)> {
    let dir = open_design_dir_read(root)?.ok_or("There are no artboards yet.")?;
    let name = resolve_board_name(&dir, name)?;
    let html = dir
        .read_bounded(&name, MAX_ARTBOARD)?
        .ok_or_else(|| format!("No artboard named {name}."))?;
    Ok((name, html))
}

/// [`read_named_unlocked`] with the board's revision (its `modified`), from one read.
pub(super) fn read_revisioned_unlocked(root: &Path, name: &str) -> Result<(String, String, u64)> {
    let dir = open_design_dir_read(root)?.ok_or("There are no artboards yet.")?;
    let name = resolve_board_name(&dir, name)?;
    let (bytes, modified) = artboard_snapshot_in(&dir, &name)?
        .ok_or_else(|| format!("No artboard named {name}."))?;
    let html = String::from_utf8(bytes).map_err(|_| "Design files must be UTF-8 text.")?;
    Ok((name, html, modified))
}

pub(crate) fn verify_pin_revision_unlocked(
    root: &Path,
    requested: &str,
    expected: u64,
) -> Result<()> {
    const CHANGED: &str =
        "This artboard changed since the preview was rendered. Refresh before pinning.";
    let dir = open_design_dir_read(root)?.ok_or(CHANGED)?;
    let name = resolve_snapshot_name(&dir, requested, requested.trim().ends_with(".html"))
        .map_err(|_| CHANGED)?;
    let snapshot = artboard_snapshot_in(&dir, &name).map_err(|_| CHANGED)?;
    snapshot.is_some_and(|(_, current)| current == expected)
        .then_some(())
        .ok_or_else(|| CHANGED.into())
}

pub(crate) struct PreviewSnapshot {
    pub(crate) name: String,
    pub(crate) html: String,
    pub(crate) artboard_modified: u64,
    pub(crate) tokens_css: String,
    pub(crate) system_modified: u64,
    pub(crate) checkout_id: String,
    pub(crate) placement: Option<BoardPlacement>,
}

/// Captures the render inputs and checkout identity in one checkout read.
pub(crate) fn preview_snapshot(root: &Path, name: &str) -> Result<PreviewSnapshot> {
    with_design_read_lock(root, || preview_snapshot_unlocked(root, name))
}

/// Captures render inputs while the caller holds the checkout lock.
pub(crate) fn preview_snapshot_unlocked(root: &Path, name: &str) -> Result<PreviewSnapshot> {
    let dir = open_design_dir_read(root)?.ok_or("There are no artboards yet.")?;
    let checkout_id = dir.checkout_token.clone();
    let name = resolve_snapshot_name(&dir, name, name.trim().ends_with(".html"))?;
    let (html, artboard_modified, tokens_css, system_modified) = preview_snapshot_in(&dir, &name)?;
    let placement = canvas_for_write_in(Some(&dir))
        .ok()
        .and_then(|(mut canvas, _)| {
            if let Some(exact) = canvas.boards.remove(&name) {
                return Some(exact);
            }
            let live_names = live_artboard_names(&dir).ok()?;
            canvas.boards.into_iter().find_map(|(key, placement)| {
                (key.eq_ignore_ascii_case(&name) && live_names.binary_search(&key).is_err())
                    .then_some(placement)
            })
        });
    recheck_live_checkout(root, &checkout_id)?;
    Ok(PreviewSnapshot {
        name,
        html,
        artboard_modified,
        tokens_css,
        system_modified,
        checkout_id,
        placement,
    })
}

pub(super) fn preview_snapshot_in(
    dir: &DesignDir,
    name: &str,
) -> Result<(String, u64, String, u64)> {
    let (bytes, modified) = artboard_snapshot_in(dir, name)?
        .ok_or_else(|| format!("No artboard named {name}."))?;
    let html = String::from_utf8(bytes).map_err(|_| "Design files must be UTF-8 text.")?;
    let system = system_read_in(Some(dir))?;
    Ok((
        html,
        modified,
        system.tokens_css,
        system.modified,
    ))
}

#[cfg(test)]
pub(crate) fn write(root: &Path, name: &str, html: &str) -> Result<Artboard> {
    with_checkout_lock(root, || {
        write_unlocked(root, name, html, MAX_TOOL_ARTBOARD, None)
    })
}

#[cfg(test)]
pub(super) fn write_ui(
    root: &Path,
    name: &str,
    html: &str,
    expected_modified: Option<u64>,
) -> Result<Artboard> {
    with_checkout_lock(root, || {
        write_unlocked(root, name, html, MAX_ARTBOARD as usize, expected_modified)
    })
}
#[cfg(test)]
pub(super) fn write_ui_checked(
    root: &Path,
    name: &str,
    html: &str,
    expected_modified: Option<u64>,
    create_only: Option<bool>,
    place: Option<bool>,
    place_near: Option<&str>,
) -> Result<Artboard> {
    with_checkout_lock(root, || {
        write_ui_checked_unlocked(
            root,
            name,
            html,
            expected_modified,
            create_only,
            place,
            place_near,
            None,
        )
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn write_ui_checked_unlocked(
    root: &Path,
    name: &str,
    html: &str,
    expected_modified: Option<u64>,
    create_only: Option<bool>,
    place: Option<bool>,
    place_near: Option<&str>,
    session_id: Option<&str>,
) -> Result<Artboard> {
    write_ui_restoring_unlocked(
        root,
        name,
        html,
        expected_modified,
        create_only,
        place,
        place_near,
        session_id,
        None,
    )
}

/// The Studio's `design_write`. `restore_token` is the board undo token a `design_delete`
/// returned ([`super::board_restore`]): when it is valid for the board this write creates,
/// the board is placed back where it stood. Its original owner returns when the HTML
/// matches the deleted board's digest. An invalid token, or one
/// presented for a board that already exists, is ignored and the write behaves as without.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_ui_restoring_unlocked(
    root: &Path,
    name: &str,
    html: &str,
    expected_modified: Option<u64>,
    create_only: Option<bool>,
    place: Option<bool>,
    place_near: Option<&str>,
    session_id: Option<&str>,
    restore_token: Option<&str>,
) -> Result<Artboard> {
    let dir = design_dir_for_write(root, true)?.ok_or("Could not create the design folder.")?;
    let (mut canvas, canvas_warning) = canvas_for_write_in(Some(&dir))?;
    let name = write_board_name(&dir, &artboard_name(name)?, expected_modified)?;
    let existed = dir.stat_file(&name)?.is_some();
    let create_only = create_only == Some(true);
    if create_only && existed {
        return Err(ARTBOARD_ALREADY_EXISTS.into());
    }
    #[cfg(test)]
    if create_only {
        super::tests::after_artboard_revision_check();
    }
    let restore = restore_token
        .filter(|_| !existed)
        .and_then(|token| verify_board_restore_binding(token, html))
        .and_then(|(token, deleted)| {
            let mut placement = verify_board_restore_token(
                &dir.checkout_root, &dir.recovery_key, &name, token,
            )?;
            // The placement can come back even when the HTML cannot substantiate its owner.
            if let Some(placement) = placement.placement.as_mut().filter(|_| deleted.is_none()) {
                placement.session_id = None;
            }
            Some((placement, deleted))
        });
    let deleted = restore.as_ref().and_then(|(_, deleted)| *deleted);
    let record_restore = |saved: Artboard| {
        if let Some(deleted) = deleted {
            if let Ok(current) = check_artboard_revision(Some(&dir), &name, Some(saved.modified)) {
                if let Some(key) = current.key {
                    record_board_restore(&dir.checkout_root, &name, deleted, key);
                }
            }
        }
        saved
    };
    let guard = if create_only || restore.is_some() {
        BoardWriteGuard::Absent(expected_modified)
    } else {
        BoardWriteGuard::Revision(expected_modified)
    };
    if place != Some(true) && place_near.is_none() && restore.is_none() {
        return write_artboard_restoring(
            &dir,
            &name,
            html,
            MAX_ARTBOARD as usize,
            guard,
        );
    }
    // Placing over an unreadable canvas.json needs an empty design folder; otherwise the
    // board is saved unplaced and the damaged file keeps every other board's owner until
    // Reset layout replaces it (see `plan_canvas_write`).
    guard.check(&dir, &name)?;
    let canvas_warning = match plan_canvas_write(&dir, canvas_warning)? {
        CanvasWrite::Save(warning) => warning,
        CanvasWrite::Keep(_) => {
            return write_artboard_restoring(
                &dir,
                &name,
                html,
                MAX_ARTBOARD as usize,
                guard,
            ).map(record_restore);
        }
    };

    canonicalize_canvas_keys(&dir, &mut canvas)?;
    // A placement (in any letter case) left behind by a board deleted outside Design is
    // stale: drop it before allocating, so the new board inherits none of its width,
    // group or theme, not even as the width the allocator reserves.
    if !existed {
        canvas
            .boards
            .retain(|board, _| !board.eq_ignore_ascii_case(&name));
    }
    // An already placed board stays exactly where it is: placing never moves it or marks
    // a spot the user chose as automatic again.
    let placement = match (canvas.boards.get(&name), restore.map(|(placement, _)| placement)) {
        (Some(current), _) => current.clone(),
        // An undone delete: the board's own placement and owner (or none) come back.
        (None, Some(BoardRestore { placement: Some(placement), .. })) => placement,
        (None, Some(BoardRestore { placement: None, .. })) => BoardPlacement {
            session_id: None,
            ..allocate_placement(&dir, &mut canvas, &name, html, None, place_near)?
        },
        // Only a board this write creates is attributed (to this write's thread, or none);
        // an existing unplaced board (e.g. one made by file tools) claims nothing.
        (None, None) => BoardPlacement {
            session_id: session_id.filter(|_| !existed).map(str::to_owned),
            ..allocate_placement(&dir, &mut canvas, &name, html, None, place_near)?
        },
    };
    canvas.boards.insert(name.clone(), placement);
    // Past the placement cap an existing board is saved unplaced; the Studio sees the
    // missing placement.
    persist_placed_artboard(
        &dir,
        &name,
        html,
        MAX_ARTBOARD as usize,
        guard,
        canvas,
        canvas_warning,
    )
    .map(|(saved, _)| record_restore(saved))
}

#[cfg(test)]
fn write_unlocked(
    root: &Path,
    name: &str,
    html: &str,
    limit: usize,
    expected_modified: Option<u64>,
) -> Result<Artboard> {
    let name = artboard_name(name)?;
    let dir = design_dir_for_write(root, true)?.ok_or("Could not create the design folder.")?;
    write_artboard_in(&dir, &name, html, limit, expected_modified.into()).map_err(String::from)
}

pub(super) fn write_artboard_in(
    dir: &DesignDir,
    name: &str,
    html: &str,
    limit: usize,
    guard: BoardWriteGuard,
) -> std::result::Result<Artboard, WriteError> {
    check_artboard_html(html, limit)?;
    sweep_stale_leftovers(dir);
    if dir.stat_file(name)?.is_none() {
        check_new_artboard_capacity(dir)?;
    }
    let expected = guard.check(dir, name)?;
    #[cfg(test)]
    super::tests::after_artboard_revision_check();
    let mut receipt = None;
    dir.publish_artboard(name, html.as_bytes(), &expected, &mut receipt)
        .map_err(|error| guard.publication_error(dir, name, error))?;
    artboard_with_key(dir, name)
        .and_then(|board| {
            let (board, key) = board.ok_or("The artboard was not saved.")?;
            if receipt.is_none_or(|receipt| receipt.key != key) {
                return Err(ARTBOARD_PUBLICATION_CONFLICT.into());
            }
            Ok(board)
        })
        .map_err(|message| WriteError {
            message,
            published: true,
        })
}

pub(super) fn check_new_artboard_capacity(dir: &DesignDir) -> Result<()> {
    if live_artboard_names(dir)?.len() >= MAX_ARTBOARDS {
        return Err(format!(
            "A checkout holds at most {MAX_ARTBOARDS} artboards."
        ));
    }
    Ok(())
}

pub(super) fn check_artboard_html(html: &str, limit: usize) -> Result<()> {
    if html.len() > limit {
        return Err(format!("Artboards are limited to {} KiB.", limit / 1024));
    }
    if html.contains('\0') {
        return Err("Artboard HTML must be text.".into());
    }
    Ok(())
}

/// A revision belongs to the exact stored filename the reader saw. A case-distinct
/// sibling (or a case-insensitive filesystem alias) cannot satisfy that revision.
pub(super) fn write_board_name(
    dir: &DesignDir,
    name: &str,
    expected_modified: Option<u64>,
) -> Result<String> {
    let stored = canonical_board_name(Some(dir), name)?;
    if stored != name && expected_modified.is_some() {
        return Err(format!(
            "Artboard conflict: this board does not exist under that spelling; it is stored as \
             '{stored}'. Pass that name with expected_modified."
        ));
    }
    Ok(stored)
}

pub(super) fn check_artboard_revision(
    dir: Option<&DesignDir>,
    name: &str,
    expected_modified: Option<u64>,
) -> Result<LiveRevision> {
    let Some(dir) = dir else {
        require_artboard_revision(None, expected_modified)?;
        return Ok(LiveRevision::absent());
    };
    if expected_modified.is_none() {
        return dir.live_revision(name);
    }
    let Some(file) = dir.open_file(name)? else {
        require_artboard_revision(None, expected_modified)?;
        return Ok(LiveRevision::absent());
    };
    let metadata = checked_read_metadata(&file)?;
    let bytes = read_stable_bytes(&file, name, MAX_ARTBOARD, &metadata)?;
    let key = FileKey::of(&file, &metadata)?;
    let revision = artboard_file_revision(&bytes, &metadata, key)?;
    require_artboard_revision(Some(artboard_revision(dir, revision)), expected_modified)?;
    LiveRevision::from_read(&file, &metadata, &bytes)
}

pub(super) const ARTBOARD_ALREADY_EXISTS: &str =
    "Artboard conflict: an artboard with that name already exists. Choose a new name.";

pub(super) fn require_artboard_absent(dir: &DesignDir, name: &str) -> Result<()> {
    if dir.stat_entry(name)?.is_some() {
        return Err(ARTBOARD_ALREADY_EXISTS.into());
    }
    Ok(())
}

pub(super) fn require_artboard_revision(current: Option<u64>, expected: Option<u64>) -> Result<()> {
    if expected.is_some() && current.is_none() {
        return Err("Artboard conflict: this board does not exist yet. Omit \
                    expected_modified when creating a new board."
            .into());
    }
    if expected.is_some() && current != expected {
        return Err(
            "Artboard conflict: it changed since this edit began. Reload before saving.".into(),
        );
    }
    Ok(())
}
