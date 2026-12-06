//! Board placements and thread attribution in `canvas.json`, and board deletion.
use crate::checkout::checkout_token;
use super::read_lock::with_design_read_lock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use super::{
    artboard_name, bounded_warning, has_disallowed_invisible, COMMENTS, DIR, MAX_ARTBOARDS,
    MAX_DESIGN_DIR_ENTRIES, Result,
};
use super::artboards::{
    artboard_in, has_overflow_artboards, live_artboard_names, unreadable_artboard_revision,
    ARTBOARDS_OVERFLOW,
};
use super::comments::{
    check_comments, check_snapshot_revision, comments_snapshot_from, open_snapshot, stored_revision,
};
use super::file_io::{checked_read_metadata, read_stable_bytes};
use super::fs::{
    design_dir_for_write, file_fingerprint, js_revision, open_design_dir_read,
    sweep_stale_leftovers, DesignDir,
};
use super::system::MAX_SYSTEM;
use super::transaction::TransactionTarget;
#[cfg(test)]
use crate::checkout::with_checkout_lock;
#[cfg(test)]
use super::comments::canvas_revision;
use std::fs;

mod delete;
mod save;
mod transaction_plan;
pub use delete::DeletedBoard;
pub(super) use delete::delete_restorable_unlocked;
#[cfg(test)]
pub(super) use delete::{delete, delete_unlocked, delete_with_writer};
pub use save::CanvasSaveResult;
pub(super) use save::{
    canonicalize_canvas_keys, canvas_save_checked, canvas_save_delta_unlocked, PlacementUpdates,
};
#[cfg(test)]
pub(super) use save::{canvas_save, canvas_save_delta};
pub(super) use transaction_plan::{write_canvas_restoring, CanvasTransactionPlan};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CanvasState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_id: Option<String>,
    pub boards: BTreeMap<String, BoardPlacement>,
    /// `canvas.json` exists but is structurally unreadable (see [`parse_canvas`]); `boards`
    /// is then empty and the Studio offers Reset layout (a full save, see
    /// [`canvas_save_checked`]). Never stored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub corrupt: bool,
    /// Why a `corrupt` canvas could not be read, or which entries of a readable one were
    /// skipped or repaired. A fixed host message that never echoes file content. Never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Board widths a placement may record, matching the preview's clamp.
pub(super) const BOARD_WIDTHS: std::ops::RangeInclusive<f64> = 200.0..=3840.0;
/// Longest group label a placement may record.
pub(super) const MAX_GROUP: usize = 100;

/// Whether `group` may be stored as a placement's group label: bounded, with no control
/// or invisible characters ([`has_disallowed_invisible`]).
pub(super) fn valid_group(group: &str) -> bool {
    group.len() <= MAX_GROUP && !has_disallowed_invisible(group, false)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BoardPlacement {
    pub x: f64,
    pub y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<BoardTheme>,
    /// The thread that created the board; it lists the board in that thread's Design tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// PandaCode chose this position (automatic placement), so a repack
    /// ([`canvas_repack_unlocked`]) may move it once the Studio has measured the board. Any
    /// user or agent move or resize clears it. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

pub(super) const MAX_SESSION_ID: usize = 128;

pub(super) fn valid_session_id(id: &str) -> bool {
    (1..=MAX_SESSION_ID).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_graphic())
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BoardTheme {
    Light,
    Dark,
}

/// The stored spelling of `name` when an artboard file already uses it, possibly in
/// another letter case. Case-insensitive volumes (macOS, Windows) open `Home.html` as
/// `home.html`, so a case variant must address the existing board, its owner and its one
/// placement rather than add a second one. An exact match wins, so case-sensitive volumes
/// holding both spellings keep them apart. A board not on disk keeps the requested
/// spelling: a stale placement (its file deleted outside Design) never renames a board
/// being created or recreated (`checkout.html` stays `checkout.html` over `Checkout.html`).
pub(super) fn canonical_board_name(dir: Option<&DesignDir>, name: &str) -> Result<String> {
    let files = match dir {
        Some(dir) => dir.names()?,
        None => Vec::new(),
    };
    let files = files
        .iter()
        .filter(|file| artboard_name(file).as_deref() == Ok(file.as_str()));
    let found = files
        .clone()
        .find(|file| *file == name)
        .or_else(|| files.clone().find(|file| file.eq_ignore_ascii_case(name)));
    Ok(found.map_or_else(|| name.to_owned(), String::clone))
}

pub fn canvas_read(root: &Path) -> Result<CanvasState> {
    with_design_read_lock(root, || canvas_read_unlocked(root))
}

/// The stored canvas. An unreadable `canvas.json` (see [`canvas_for_write_in`]) reads as an
/// empty canvas marked `corrupt`, with the reason in `warning` and the damaged file's
/// revision in `modified`, so the Studio can offer Reset layout: a full save with that
/// revision ([`canvas_save_checked`]). That holds at any size: a file over
/// [`MAX_CANVAS_BACKUP`] is never read, its revision comes from its metadata.
pub(super) fn canvas_read_unlocked(root: &Path) -> Result<CanvasState> {
    let dir = open_design_dir_read(root)?;
    let (mut canvas, warning) = canvas_for_write_in(dir.as_ref())?;
    if canvas.corrupt {
        canvas.modified = Some(canvas_file_revision(dir.as_ref())?);
        canvas.warning = warning;
    }
    // The Studio lists the first MAX_ARTBOARDS boards; say so when there are more.
    if let Some(dir) = dir.as_ref() {
        if has_overflow_artboards(dir)? {
            canvas.warning = bounded_warning(
                &canvas
                    .warning
                    .take()
                    .into_iter()
                    .chain([ARTBOARDS_OVERFLOW.to_owned()])
                    .collect::<Vec<_>>(),
            );
        }
    }
    canvas.checkout_id = Some(checkout_token(root)?);
    Ok(canvas)
}

/// The revision of `canvas.json` as stored, readable or not. Up to [`MAX_CANVAS_BACKUP`] it
/// hashes the bytes like every other design file; a larger file is never loaded, so its
/// revision is derived from its pinned identity, length and timestamps ([`FileKey`]).
pub(super) fn canvas_file_revision(dir: Option<&DesignDir>) -> Result<u64> {
    stored_revision(dir, "canvas.json", MAX_CANVAS_BACKUP)
}

/// Most placement entries a readable `canvas.json` may list. Stale entries (boards deleted
/// outside Design) are pruned on the next save, before the [`MAX_ARTBOARDS`] cap applies.
pub(super) const MAX_STORED_PLACEMENTS: usize = MAX_DESIGN_DIR_ENTRIES;
const CANVAS_NOT_UTF8: &str = "Invalid canvas.json (not UTF-8 text); using an empty canvas";
const CANVAS_NOT_OBJECT: &str =
    "Invalid canvas.json (expected an object with a boards object); using an empty canvas";
const CANVAS_VERSION: &str = "Invalid canvas.json (unsupported version); using an empty canvas";
const CANVAS_OWNER: &str =
    "Invalid canvas.json (a board owner is not valid); using an empty canvas";

#[cfg(all(test, unix))]
pub(super) fn canvas_snapshot_from(file: Option<fs::File>) -> Result<CanvasState> {
    load_canvas(file)?
}

/// Reads `canvas.json`: `Ok(Err(warning))` when it is structurally unreadable (see
/// [`parse_canvas`]); filesystem failures stay errors. A file over [`MAX_SYSTEM`] is never
/// read. A missing file is an empty canvas at revision 0.
fn load_canvas(file: Option<fs::File>) -> Result<std::result::Result<CanvasState, String>> {
    let Some(file) = file else {
        return Ok(Ok(CanvasState {
            modified: Some(0),
            ..CanvasState::default()
        }));
    };
    let metadata = checked_read_metadata(&file)?;
    if metadata.len() > MAX_SYSTEM {
        return Ok(Err(format!(
            "Invalid canvas.json (larger than {} KiB); using an empty canvas",
            MAX_SYSTEM / 1024
        )));
    }
    let bytes = read_stable_bytes(&file, "canvas.json", MAX_SYSTEM, &metadata)?;
    let modified = js_revision(file_fingerprint(&bytes, &metadata)?);
    Ok(parse_canvas(&bytes).map(|canvas| CanvasState {
        modified: Some(modified),
        ..canvas
    }))
}

/// Parses stored `canvas.json` bytes. Structural damage fails closed with a fixed warning
/// (the canvas is then `corrupt`): bytes that are not UTF-8 or JSON, a non-object, a
/// `version` other than 1, a missing or non-object `boards`, more than
/// [`MAX_STORED_PLACEMENTS`] entries, or any present `sessionId` that is not a valid owner
/// (ownership is never guessed). Otherwise each entry stands alone: one whose key is not a
/// stored artboard name or which is not an object is skipped; malformed `x`/`y` read as 0
/// and malformed `width`/`group`/`theme` are dropped, keeping the entry and its owner;
/// unknown fields are ignored. Every warning is a fixed count message that never echoes a
/// field name or value from the file.
pub(super) fn parse_canvas(bytes: &[u8]) -> std::result::Result<CanvasState, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| CANVAS_NOT_UTF8.to_owned())?;
    let value: Value = serde_json::from_str(text).map_err(|error| {
        format!(
            "Invalid canvas.json (not valid JSON at line {}, col {}); using an empty canvas",
            error.line(),
            error.column()
        )
    })?;
    let Value::Object(top) = value else {
        return Err(CANVAS_NOT_OBJECT.into());
    };
    let mut unknown = 0usize;
    let mut entries = None;
    for (key, value) in top {
        match key.as_str() {
            "boards" => entries = Some(value),
            "version" if value.as_u64() == Some(1) => {}
            "version" => return Err(CANVAS_VERSION.into()),
            // Runtime-only fields a saved read may carry; never stored by PandaCode.
            "modified" | "checkoutId" | "corrupt" | "warning" => {}
            _ => unknown += 1,
        }
    }
    let Some(Value::Object(entries)) = entries else {
        return Err(CANVAS_NOT_OBJECT.into());
    };
    if entries.len() > MAX_STORED_PLACEMENTS {
        return Err(format!(
            "Invalid canvas.json (more than {MAX_STORED_PLACEMENTS} placements); using an \
             empty canvas"
        ));
    }
    let mut boards = BTreeMap::new();
    let (mut skipped, mut repaired) = (0usize, 0usize);
    for (name, entry) in entries {
        let Value::Object(fields) = entry else {
            skipped += 1;
            continue;
        };
        if artboard_name(&name).as_deref() != Ok(name.as_str()) {
            skipped += 1;
            continue;
        }
        let placement = salvage_placement(fields, &mut repaired, &mut unknown)?;
        boards.insert(name, placement);
    }
    let mut parts = Vec::new();
    if skipped > 0 {
        parts.push(format!(
            "Skipped {skipped} invalid board placement(s) in canvas.json."
        ));
    }
    if repaired > 0 {
        parts.push(format!(
            "Repaired {repaired} malformed placement field(s) in canvas.json."
        ));
    }
    if unknown > 0 {
        parts.push(format!(
            "Ignored {unknown} unknown field(s) in canvas.json."
        ));
    }
    Ok(CanvasState {
        boards,
        warning: bounded_warning(&parts),
        ..CanvasState::default()
    })
}

/// One placement entry of a structurally readable canvas (see [`parse_canvas`]).
fn salvage_placement(
    fields: serde_json::Map<String, Value>,
    repaired: &mut usize,
    unknown: &mut usize,
) -> std::result::Result<BoardPlacement, String> {
    let mut placement = BoardPlacement {
        x: 0.0,
        y: 0.0,
        width: None,
        group: None,
        theme: None,
        session_id: None,
        auto: false,
    };
    let (mut has_x, mut has_y) = (false, false);
    for (field, value) in fields {
        let finite = value.as_f64().filter(|n| n.is_finite());
        match field.as_str() {
            "sessionId" => match value {
                Value::Null => {}
                Value::String(id) if valid_session_id(&id) => placement.session_id = Some(id),
                _ => return Err(CANVAS_OWNER.into()),
            },
            "x" => {
                has_x = finite.is_some();
                placement.x = finite.unwrap_or(0.0);
            }
            "y" => {
                has_y = finite.is_some();
                placement.y = finite.unwrap_or(0.0);
            }
            _ if value.is_null()
                && matches!(field.as_str(), "width" | "group" | "theme" | "auto") => {}
            "auto" => match value {
                Value::Bool(auto) => placement.auto = auto,
                _ => *repaired += 1,
            },
            "width" => match finite.filter(|w| BOARD_WIDTHS.contains(w)) {
                Some(width) => placement.width = Some(width),
                None => *repaired += 1,
            },
            "group" => match value {
                Value::String(group) if valid_group(&group) => placement.group = Some(group),
                _ => *repaired += 1,
            },
            "theme" => match serde_json::from_value::<BoardTheme>(value) {
                Ok(theme) => placement.theme = Some(theme),
                Err(_) => *repaired += 1,
            },
            _ => *unknown += 1,
        }
    }
    *repaired += usize::from(!has_x) + usize::from(!has_y);
    Ok(placement)
}

pub(super) fn canvas_for_write(root: &Path) -> Result<(CanvasState, Option<String>)> {
    let dir = open_design_dir_read(root)?;
    canvas_for_write_in(dir.as_ref())
}

/// The stored canvas and, when it is structurally unreadable, the warning that makes it
/// `corrupt` (an empty canvas). Per-entry repairs of a readable canvas are reported in its
/// own `warning` instead, and do not make it corrupt.
pub(super) fn canvas_for_write_in(
    dir: Option<&DesignDir>,
) -> Result<(CanvasState, Option<String>)> {
    Ok(match load_canvas(open_snapshot(dir, "canvas.json")?)? {
        Ok(canvas) => (canvas, None),
        Err(warning) => (
            CanvasState {
                corrupt: true,
                ..CanvasState::default()
            },
            Some(warning),
        ),
    })
}

/// Drops placements whose board file no longer exists, comparing case-insensitively with
/// the artboard names in the design folder (no stat, so a board that is merely unreadable
/// keeps its owner), except `keep`, a board a write is creating. Boards deleted outside
/// Design then never count against the [`MAX_ARTBOARDS`] placement cap. Returns how many
/// placements were dropped.
pub(super) fn prune_stale_placements(
    dir: &DesignDir,
    canvas: &mut CanvasState,
    keep: Option<&str>,
) -> Result<usize> {
    let files: Vec<String> = dir
        .names()?
        .into_iter()
        .filter(|file| artboard_name(file).as_deref() == Ok(file.as_str()))
        .collect();
    let before = canvas.boards.len();
    canvas.boards.retain(|key, _| {
        keep.is_some_and(|keep| keep.eq_ignore_ascii_case(key))
            || files.iter().any(|file| file.eq_ignore_ascii_case(key))
    });
    Ok(before - canvas.boards.len())
}

pub(super) fn check_canvas(canvas: &CanvasState) -> Result<()> {
    check_canvas_within(canvas, MAX_ARTBOARDS)
}

/// [`check_canvas`] with a placement cap of `limit`: a delete only removes placements, so
/// it checks against [`MAX_STORED_PLACEMENTS`] and can bring an over-full canvas (more than
/// [`MAX_ARTBOARDS`] live placements) back under the cap.
pub(super) fn check_canvas_within(canvas: &CanvasState, limit: usize) -> Result<()> {
    if canvas.boards.len() > limit {
        return Err("Too many canvas placements.".into());
    }
    for (name, board) in &canvas.boards {
        check_placement(name, board)?;
    }
    Ok(())
}

fn check_placement(name: &str, board: &BoardPlacement) -> Result<()> {
    if artboard_name(name)? != name
        || !board.x.is_finite()
        || !board.y.is_finite()
        || board.width.is_some_and(|w| !BOARD_WIDTHS.contains(&w))
        || board.group.as_deref().is_some_and(|s| !valid_group(s))
        || board
            .session_id
            .as_deref()
            .is_some_and(|id| !valid_session_id(id))
    {
        return Err("Invalid canvas placement.".into());
    }
    Ok(())
}

/// Where an explicit recovery keeps the unreadable `canvas.json` it replaces.
pub(super) const CANVAS_BACKUP: &str = "canvas.json.corrupt";
const CANVAS_FILE: &str = "canvas.json";
/// Largest unreadable `canvas.json` a recovery copies byte for byte; a larger one is moved
/// to the backup instead, and its revision never needs a full read.
pub(super) const MAX_CANVAS_BACKUP: u64 = MAX_SYSTEM * 4;

/// What a write may do with `canvas.json` (see [`plan_canvas_write`]).
#[derive(Debug, PartialEq)]
pub(super) enum CanvasWrite {
    /// Save the new canvas; carries the warning to surface, if any.
    Save(Option<String>),
    /// Leave the unreadable `canvas.json` untouched; carries the warning to surface.
    Keep(String),
}

/// Decides whether a board write may replace `canvas.json`. A readable canvas always may.
/// An unreadable one is the only record of which thread owns each board, so a write keeps
/// it as it is while any board exists on disk, even a write that passed the revision of the
/// board it inspected: replacing it would leave every other board unowned. With no board
/// on disk nothing is owned,
/// so its bytes can be backed up and replaced after validation. The only
/// other recovery is Reset layout in Design Studio, a full save ([`canvas_save_checked`]).
pub(super) fn plan_canvas_write(
    dir: &DesignDir,
    canvas_warning: Option<String>,
) -> Result<CanvasWrite> {
    let Some(warning) = canvas_warning else {
        return Ok(CanvasWrite::Save(None));
    };
    if live_artboard_names(dir)?.is_empty() {
        return Ok(CanvasWrite::Save(Some(warning)));
    }
    Ok(CanvasWrite::Keep(format!(
        "{warning}. canvas.json was left unchanged so existing boards keep their owning \
         threads; the board file was saved without a canvas placement. To repair the \
         canvas, use Reset layout in Design Studio (it keeps the unreadable file as \
         {DIR}/{CANVAS_BACKUP})."
    )))
}


pub(super) fn encode_canvas(canvas: &CanvasState) -> Result<String> {
    #[derive(Serialize)]
    struct StoredCanvas<'a> {
        boards: &'a BTreeMap<String, BoardPlacement>,
    }
    let text = serde_json::to_string_pretty(&StoredCanvas {
        boards: &canvas.boards,
    })
    .map_err(|e| e.to_string())?
        + "\n";
    if text.len() as u64 > MAX_SYSTEM {
        return Err("Design data is too large or contains NUL.".into());
    }
    Ok(text)
}
