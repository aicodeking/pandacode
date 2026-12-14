//! Automatic board placement on the canvas, and the repack that re-flows automatically
//! placed boards once the Studio has measured them.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use super::{artboard_name, screenshot, MAX_DESIGN_DIR_ENTRIES, Result};
use super::artboards::live_artboard_names;
use super::canvas::{
    canonicalize_canvas_keys, canvas_file_revision, canvas_for_write_in, check_canvas,
    encode_canvas, prune_stale_placements, write_canvas_restoring, BoardPlacement, CanvasState,
};
use super::comments::check_snapshot_revision;
use super::file_io::checked_read_metadata;
use super::fs::{design_dir_for_write, sweep_stale_leftovers, DesignDir};
#[cfg(test)]
use crate::checkout::with_checkout_lock;

/// Gap between automatically placed boards, across a row and between rows.
pub(super) const PLACEMENT_GAP: f64 = 100.0;
/// Automatic placement wraps to a new row after this many boards.
const BOARDS_PER_ROW: usize = 4;
/// The header the canvas draws above every board, counted in its placed height.
pub(super) const BOARD_HEADER: f64 = 84.0;
/// Content height counted for a board that declares no `artboard-height`: a typical
/// desktop viewport. The Studio measures the real height and repacks automatically placed
/// boards ([`canvas_repack_unlocked`]), so this only has to be a realistic first guess.
pub(super) const UNDECLARED_HEIGHT: f64 = 900.0;
/// Declared and measured content heights are clamped to this range.
pub(super) const CONTENT_HEIGHTS: std::ops::RangeInclusive<f64> = 1.0..=6000.0;

/// Height a board takes on the canvas when placing: its declared `artboard-height` (clamped
/// to 1–6000), else [`UNDECLARED_HEIGHT`], plus [`BOARD_HEADER`].
pub(super) fn placed_height(html: Option<&str>) -> f64 {
    let content = html
        .and_then(screenshot::artboard_height_meta)
        .map_or(UNDECLARED_HEIGHT, f64::from);
    content + BOARD_HEADER
}

/// A placed board's extent on the canvas, as automatic placement sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Extent {
    pub(super) left: f64,
    pub(super) right: f64,
    pub(super) top: f64,
    pub(super) height: f64,
}

/// The next free slot in reading order for automatic placement: right of the lowest row
/// (boards sharing the largest `top`) while it holds fewer than `BOARDS_PER_ROW` boards,
/// otherwise at `x = 0` below that row's tallest board plus [`PLACEMENT_GAP`].
pub(super) fn next_row_slot(bounds: &[Extent]) -> (f64, f64) {
    let Some(row_top) = bounds.iter().map(|b| b.top).reduce(f64::max) else {
        return (0.0, 0.0);
    };
    let row: Vec<&Extent> = bounds.iter().filter(|b| b.top == row_top).collect();
    if row.len() < BOARDS_PER_ROW {
        let right = row.iter().map(|b| b.right).reduce(f64::max).unwrap_or(0.0);
        (right + PLACEMENT_GAP, row_top)
    } else {
        let tallest = row.iter().map(|b| b.height).reduce(f64::max).unwrap_or(0.0);
        (0.0, row_top + tallest + PLACEMENT_GAP)
    }
}

/// Moves `x` right, past every board in `bounds` that a `width` × `height` board at
/// `(x, y)` would overlap.
fn clear_overlaps(bounds: &[Extent], mut x: f64, y: f64, width: f64, height: f64) -> f64 {
    while let Some(right) = bounds
        .iter()
        .filter_map(|b| {
            (b.left < x + width && x < b.right && b.top < y + height && y < b.top + b.height)
                .then_some(b.right)
        })
        .reduce(f64::max)
    {
        x = right + PLACEMENT_GAP;
    }
    x
}

/// Bytes of a board read when sizing it for placement: room for the head's
/// `artboard-width` and `artboard-height` meta tags, never the whole board (placement sizes
/// every live board under the checkout lock).
const SIZE_PREFIX: u64 = 32 * 1024;

/// The first [`SIZE_PREFIX`] bytes of `board` as text, or `None` when it cannot be read.
fn board_head(dir: &DesignDir, board: &str) -> Option<String> {
    use std::io::Read;
    let file = dir.open_file(board).ok().flatten()?;
    checked_read_metadata(&file).ok()?;
    let mut bytes = Vec::new();
    file.take(SIZE_PREFIX).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Width and placed height of an existing board: the placement's width, else the board's
/// declared width (1280 when unreadable or declared past [`SIZE_PREFIX`]); the height as
/// [`placed_height`].
fn board_size(dir: &DesignDir, board: &str, placement: Option<&BoardPlacement>) -> (f64, f64) {
    let html = board_head(dir, board);
    let width = placement.and_then(|p| p.width).unwrap_or_else(|| {
        html.as_deref()
            .and_then(|html| screenshot::artboard_width(html, None).ok())
            .map_or(1280.0, f64::from)
    });
    (width, placed_height(html.as_deref()))
}

/// An automatic placement for `name` (marked `auto`) where a repack ([`repack_auto_placements`])
/// would flow it: after the other automatic boards in rows from the canvas origin, moved
/// right past boards the user or an agent placed. So a new board does not jump when the
/// Studio first measures and repacks. With an explicit `width` (which makes the board
/// fixed) it takes the next reading-order slot after every board. Right of `near` when it
/// names a board (the Studio's Duplicate), and then fixed (`auto: false`) like a board
/// with an explicit width: the place was chosen beside its source, so a repack leaves it
/// there. Live boards without a placement are flowed first, in the same rows, and marked `auto`.
pub(super) fn allocate_placement(
    dir: &DesignDir,
    canvas: &mut CanvasState,
    name: &str,
    html: &str,
    width: Option<f64>,
    near: Option<&str>,
) -> Result<BoardPlacement> {
    let mut bounds = Vec::new();
    let mut fixed = Vec::new();
    let mut autos = Vec::new();
    let mut unplaced = Vec::new();
    let mut source = None;
    let mut source_width = None;
    let mut source_group = None;
    let mut source_theme = None;
    for board in live_artboard_names(dir)?
        .into_iter()
        .filter(|board| board != name)
    {
        let placement = canvas.boards.get(&board);
        let is_source = near == Some(board.as_str());
        if is_source {
            source_width = placement.and_then(|p| p.width);
            source_group = placement.and_then(|p| p.group.clone());
            source_theme = placement.and_then(|p| p.theme);
        }
        let (board_width, height) = board_size(dir, &board, placement);
        if let Some(placement) = placement {
            let extent = Extent {
                left: placement.x,
                right: placement.x + board_width,
                top: placement.y,
                height,
            };
            bounds.push(extent);
            if placement.auto {
                autos.push((placement.y, placement.x, board_width, height));
            } else {
                fixed.push(extent);
            }
            if is_source {
                source = Some((extent.right + PLACEMENT_GAP, placement.y));
            }
        } else {
            unplaced.push((board, board_width, height, is_source));
        }
    }

    // The repack's flow of the automatic boards, in reading order, dodging fixed boards.
    autos.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut flowed: Vec<Extent> = Vec::new();
    for (_, _, width, height) in autos {
        let (x, y) = next_row_slot(&flowed);
        let x = clear_overlaps(&fixed, x, y, width, height);
        flowed.push(extent_at(x, y, width, height));
    }
    // A board joining the flow takes the next slot. It also dodges every board actually on
    // the canvas: the same spot as a repack once the automatic boards have settled there,
    // and never on top of one that has not been repacked yet.
    let join = |flowed: &mut Vec<Extent>, bounds: &mut Vec<Extent>, width: f64, height: f64| {
        let (x, y) = next_row_slot(flowed);
        let extent = extent_at(clear_overlaps(bounds, x, y, width, height), y, width, height);
        flowed.push(extent);
        bounds.push(extent);
        extent
    };
    // Boards without a placement (made by file tools) join first, in the same rows.
    for (board, width, height, is_source) in unplaced {
        let extent = join(&mut flowed, &mut bounds, width, height);
        canvas
            .boards
            .insert(board, auto_placement(extent.left, extent.top));
        if is_source {
            source = Some((extent.right + PLACEMENT_GAP, extent.top));
        }
    }
    let effective_width = width.or(source_width);
    let new_width = match effective_width.or_else(|| canvas.boards.get(name).and_then(|p| p.width))
    {
        Some(width) => width,
        None => f64::from(screenshot::artboard_width(html, None)?),
    };
    let new_height = placed_height(Some(html));
    let (x, y) = match source {
        Some((x, y)) => (clear_overlaps(&bounds, x, y, new_width, new_height), y),
        // An explicit width makes the board fixed (a repack leaves it alone), so it takes
        // the next reading-order slot after every board instead of joining the flow.
        None if width.is_some() => {
            let (x, y) = next_row_slot(&bounds);
            (clear_overlaps(&bounds, x, y, new_width, new_height), y)
        }
        None => {
            let extent = join(&mut flowed, &mut bounds, new_width, new_height);
            (extent.left, extent.top)
        }
    };
    let mut placement = auto_placement(x, y);
    // Beside its source is a chosen position, not a slot of the flow: fixed like a board
    // with an explicit width, so the next repack does not yank the copy away from it.
    placement.auto = source.is_none();
    Ok(BoardPlacement {
        width: effective_width,
        group: source_group,
        theme: source_theme,
        ..placement
    })
}

fn extent_at(x: f64, y: f64, width: f64, height: f64) -> Extent {
    Extent {
        left: x,
        right: x + width,
        top: y,
        height,
    }
}

fn auto_placement(x: f64, y: f64) -> BoardPlacement {
    BoardPlacement {
        x,
        y,
        width: None,
        group: None,
        theme: None,
        session_id: None,
        auto: true,
    }
}

/// Most measured heights one repack accepts (one per board the folder can hold).
const MAX_MEASURED: usize = MAX_DESIGN_DIR_ENTRIES;

/// `design_canvas_repack` input: the content height (without the header) the Studio
/// measured for each board, keyed by stored filename.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct MeasuredHeights(pub BTreeMap<String, f64>);

/// What a repack saved: the new canvas revision, the boards it moved, and every
/// placement after the repack.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasRepackResult {
    pub modified: u64,
    pub moved: Vec<String>,
    pub boards: BTreeMap<String, BoardPlacement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn check_measured(measured: &MeasuredHeights) -> Result<()> {
    if measured.0.len() > MAX_MEASURED {
        return Err("Too many measured heights.".into());
    }
    for (name, height) in &measured.0 {
        if artboard_name(name)? != *name || !height.is_finite() || *height < 0.0 {
            return Err("Invalid measured height.".into());
        }
    }
    Ok(())
}

/// Re-flows only the `auto` placements into rows of [`BOARDS_PER_ROW`], in their current
/// reading order (top, then left), from the canvas origin. A row is as tall as its tallest
/// board: the measured content height (clamped to [`CONTENT_HEIGHTS`]; a board the Studio did
/// not measure keeps its [`placed_height`] estimate) plus [`BOARD_HEADER`], then
/// [`PLACEMENT_GAP`]. Boards the user or an agent placed stay where they are; an automatic
/// board that would overlap one moves right past it. Returns the boards that moved.
pub(super) fn repack_auto_placements(
    dir: &DesignDir,
    canvas: &mut CanvasState,
    measured: &MeasuredHeights,
) -> Vec<String> {
    let size = |board: &str, placement: &BoardPlacement| {
        let (width, estimate) = board_size(dir, board, Some(placement));
        let height = measured.0.get(board).map_or(estimate, |content| {
            content.clamp(*CONTENT_HEIGHTS.start(), *CONTENT_HEIGHTS.end()) + BOARD_HEADER
        });
        (width, height)
    };
    let fixed: Vec<Extent> = canvas
        .boards
        .iter()
        .filter(|(_, placement)| !placement.auto)
        .map(|(board, placement)| {
            let (width, height) = size(board, placement);
            Extent {
                left: placement.x,
                right: placement.x + width,
                top: placement.y,
                height,
            }
        })
        .collect();
    let mut order: Vec<(String, f64, f64)> = canvas
        .boards
        .iter()
        .filter(|(_, placement)| placement.auto)
        .map(|(board, placement)| (board.clone(), placement.y, placement.x))
        .collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)));
    let mut flowed: Vec<Extent> = Vec::new();
    let mut moved = Vec::new();
    for (board, _, _) in order {
        let Some(placement) = canvas.boards.get_mut(&board) else {
            continue;
        };
        let (width, height) = size(&board, placement);
        let (x, y) = next_row_slot(&flowed);
        let x = clear_overlaps(&fixed, x, y, width, height);
        flowed.push(Extent {
            left: x,
            right: x + width,
            top: y,
            height,
        });
        if (placement.x, placement.y) != (x, y) {
            (placement.x, placement.y) = (x, y);
            moved.push(board);
        }
    }
    moved
}

/// `design_canvas_repack`: re-flows the automatically placed boards with the heights the
/// Studio measured ([`repack_auto_placements`]) and saves the canvas, guarded by the canvas
/// revision like any placement save. Refused while `canvas.json` is unreadable. Owners and
/// every other placement field are kept; nothing is written when no board moves.
pub(super) fn canvas_repack_unlocked(
    root: &Path,
    measured: &MeasuredHeights,
    expected_modified: Option<u64>,
) -> Result<CanvasRepackResult> {
    check_measured(measured)?;
    let dir = design_dir_for_write(root, false)?;
    check_snapshot_revision(
        expected_modified,
        canvas_file_revision(dir.as_ref())?,
        "Canvas",
    )?;
    let Some(dir) = dir else {
        return Ok(CanvasRepackResult {
            modified: canvas_file_revision(None)?,
            moved: Vec::new(),
            boards: BTreeMap::new(),
            warning: None,
        });
    };
    let (mut canvas, canvas_warning) = canvas_for_write_in(Some(&dir))?;
    if let Some(warning) = canvas_warning {
        return Err(format!(
            "canvas.json is unreadable, so boards cannot be repacked ({warning}). Use Reset \
             layout in Design Studio to replace it."
        ));
    }
    sweep_stale_leftovers(&dir);
    canonicalize_canvas_keys(&dir, &mut canvas)?;
    prune_stale_placements(&dir, &mut canvas, None)?;
    let moved = repack_auto_placements(&dir, &mut canvas, measured);
    if !moved.is_empty() {
        check_canvas(&canvas)?;
        let text = encode_canvas(&canvas)?;
        write_canvas_restoring(&dir, text.as_bytes(), None, || Ok(()))?;
    }
    Ok(CanvasRepackResult {
        modified: canvas_file_revision(Some(&dir))?,
        moved,
        boards: canvas.boards,
        warning: canvas.warning,
    })
}

#[cfg(test)]
pub(super) fn canvas_repack(
    root: &Path,
    measured: &MeasuredHeights,
    expected_modified: Option<u64>,
) -> Result<CanvasRepackResult> {
    with_checkout_lock(root, || {
        canvas_repack_unlocked(root, measured, expected_modified)
    })
}

#[test]
fn board_size_reads_only_the_head_of_a_board() {
    let root = std::env::temp_dir().join(format!(
        "pandacode-design-size-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let dir = design_dir_for_write(&root, true).unwrap().unwrap();
    let meta = "<meta name=artboard-width content=390><meta name=artboard-height content=700>";
    let padding = "<p>x</p>".repeat(SIZE_PREFIX as usize / 8 + 1);
    dir.write_atomic("head.html", format!("{meta}{padding}").as_bytes())
        .unwrap();
    dir.write_atomic("tail.html", format!("{padding}{meta}").as_bytes())
        .unwrap();
    assert_eq!(
        board_size(&dir, "head.html", None),
        (390.0, 700.0 + BOARD_HEADER)
    );
    // Meta tags past the prefix are never read: the defaults apply.
    assert_eq!(
        board_size(&dir, "tail.html", None),
        (1280.0, UNDECLARED_HEIGHT + BOARD_HEADER)
    );
    assert_eq!(
        board_size(&dir, "missing.html", None),
        (1280.0, UNDECLARED_HEIGHT + BOARD_HEADER)
    );
    std::fs::remove_dir_all(root).unwrap();
}
