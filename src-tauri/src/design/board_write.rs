//! Revision-checked board writes with rollback: the storage layer under the Studio's own
//! saves, the agent tools and comment saves. Nothing here depends on the agent-tool layer
//! (`tools`); the tools and the Studio both call down into it.
use super::{Artboard, MAX_ARTBOARD, MAX_ARTBOARDS, Result};
use super::artboards::{
    artboard_in, check_artboard_html, check_artboard_revision, check_new_artboard_capacity,
    require_artboard_absent, require_artboard_revision, write_artboard_in, ARTBOARD_ALREADY_EXISTS,
};
use super::canvas::{
    check_canvas, encode_canvas, prune_stale_placements, CanvasState, CanvasTransactionPlan,
};
use super::fs::{sweep_stale_leftovers, ARTBOARD_PUBLICATION_CONFLICT, DesignDir, WriteError};
use super::transaction::{LiveRevision, TransactionTarget};

#[derive(Clone, Copy)]
pub(super) enum BoardWriteGuard {
    Revision(Option<u64>),
    Absent(Option<u64>),
}

impl From<Option<u64>> for BoardWriteGuard {
    fn from(expected_modified: Option<u64>) -> Self {
        Self::Revision(expected_modified)
    }
}

impl BoardWriteGuard {
    pub(super) fn check(self, dir: &DesignDir, name: &str) -> Result<LiveRevision> {
        match self {
            Self::Revision(expected) => check_artboard_revision(Some(dir), name, expected),
            Self::Absent(expected) => {
                require_artboard_absent(dir, name)?;
                require_artboard_revision(None, expected)?;
                Ok(LiveRevision::absent())
            }
        }
    }

    pub(super) fn publication_error(
        self,
        dir: &DesignDir,
        name: &str,
        mut error: WriteError,
    ) -> WriteError {
        if matches!(self, Self::Absent(_))
            && !error.published
            && (error.message == ARTBOARD_PUBLICATION_CONFLICT
                || dir.stat_entry(name).is_ok_and(|entry| entry.is_some()))
        {
            error.message = ARTBOARD_ALREADY_EXISTS.into();
        }
        error
    }
}

/// Puts `name` back as `previous` held it (bytes and mtime), or removes it when it did
/// not exist, and joins any rollback failure onto `error`.
pub(super) fn restore_after(
    dir: &DesignDir,
    name: &str,
    previous: Option<&(Vec<u8>, std::time::SystemTime)>,
    error: String,
) -> String {
    let restored = match previous {
        Some((bytes, modified)) => dir.write_atomic_with_mtime(name, bytes, Some(*modified)),
        None => dir.unlink_file(name).and_then(|()| dir.sync()),
    };
    match restored {
        Ok(()) => error,
        Err(rollback) => format!("{error}; rollback failed: {rollback}"),
    }
}

/// Refusal to replace `name` while the board on disk is larger than [`MAX_ARTBOARD`]: its
/// bytes cannot be snapshotted for rollback, so the write is refused before anything is
/// published.
pub(super) fn oversized_previous_board(name: &str) -> String {
    format!(
        "{name} on disk is larger than {} KiB, so it cannot be backed up before it is \
         replaced; delete it or shrink it outside Design, then save again.",
        MAX_ARTBOARD / 1024
    )
}

/// Writes `name` and then runs `save_placement`, putting the previous board back (bytes and
/// mtime, or removing a new board) when anything fails after the board was published. A
/// previous board larger than [`MAX_ARTBOARD`] is refused ([`oversized_previous_board`])
/// rather than replaced without a rollback snapshot.
/// The caller holds the checkout lock across the artboard and placement writes.
pub(super) fn write_with_placement(
    dir: &DesignDir,
    name: &str,
    html: &str,
    limit: usize,
    guard: impl Into<BoardWriteGuard>,
    save_placement: impl FnOnce() -> Result<()>,
) -> Result<Artboard> {
    check_artboard_html(html, limit)?;
    sweep_stale_leftovers(dir);
    let guard = guard.into();
    let expected = match guard {
        BoardWriteGuard::Revision(_) => dir.live_revision(name)?,
        BoardWriteGuard::Absent(_) => guard.check(dir, name)?,
    };
    let before = dir.stat_file(name)?;
    if before.is_none() {
        check_new_artboard_capacity(dir)?;
    }
    // The previous bytes are the rollback snapshot. A board on disk past MAX_ARTBOARD
    // (written outside Design) cannot be snapshotted, so it is never replaced: a failure
    // after publishing would otherwise leave neither the old nor the new board behind.
    if matches!(guard, BoardWriteGuard::Absent(_)) && before.is_some() {
        return Err(ARTBOARD_ALREADY_EXISTS.into());
    }
    let previous = match &before {
        Some(stat) if stat.len() > MAX_ARTBOARD => {
            return Err(oversized_previous_board(name));
        }
        Some(stat) => Some((
            dir.read_bytes_bounded(name, MAX_ARTBOARD)?
                .ok_or("Design file disappeared.")?,
            stat.modified,
        )),
        None => None,
    };
    guard.check(dir, name)?;
    let mut receipt = None;
    let published = dir.publish_artboard(name, html.as_bytes(), &expected, &mut receipt);
    let restore = |error: String| {
        let rollback = (|| {
            let receipt = receipt.as_ref().ok_or(ARTBOARD_PUBLICATION_CONFLICT)?;
            match &previous {
                Some((bytes, modified)) => {
                    dir.write_recovery_file(name, bytes, Some(*modified), receipt)
                }
                None => dir.with_recovery_destination(name, receipt, || Ok(())),
            }
        })();
        match rollback.and_then(|()| dir.sync()) {
            Ok(()) => error,
            Err(rollback) => format!("{error}; rollback failed: {rollback}"),
        }
    };
    match published {
        Ok(()) => {}
        // A write that failed after its rename published the board (the entry check, the
        // folder flush or the read-back) leaves new bytes behind: put the old ones back.
        Err(error) if error.published => {
            return Err(restore(error.message));
        }
        Err(error) => return Err(guard.publication_error(dir, name, error).message),
    }
    let finish = || {
        let saved = artboard_in(dir, name)?.ok_or("The artboard was not saved.")?;
        if Some(&dir.live_revision(name)?) != receipt.as_ref() {
            return Err(ARTBOARD_PUBLICATION_CONFLICT.into());
        }
        save_placement()?;
        Ok(saved)
    };
    finish().map_err(restore)
}

/// [`write_artboard_in`] for a write that adds no placement, with the rollback of
/// [`write_with_placement`]: when the write fails after its rename published the board,
/// the previous bytes and mtime are put back (or a new board removed).
pub(super) fn write_artboard_restoring(
    dir: &DesignDir,
    name: &str,
    html: &str,
    limit: usize,
    guard: impl Into<BoardWriteGuard>,
) -> Result<Artboard> {
    write_with_placement(dir, name, html, limit, guard, || Ok(()))
}

/// Refusal for a new board that would take a placement past [`MAX_ARTBOARDS`].
pub(super) const PLACEMENTS_FULL: &str = "Design folder already has 100 placed artboards; \
     delete or archive an unused board before adding another.";
/// Warning for an existing board saved without a placement past [`MAX_ARTBOARDS`].
pub(super) const PLACEMENTS_FULL_SAVED_UNPLACED: &str = "Design folder already has 100 placed \
     boards; saved the artboard without adding a canvas placement.";

/// Saves `name` with `canvas` (holding its `placement`) and returns the saved board and a
/// warning. When the canvas would hold more than [`MAX_ARTBOARDS`] live placements, an
/// existing board is still saved, unplaced and with [`PLACEMENTS_FULL_SAVED_UNPLACED`],
/// while a new one is refused with [`PLACEMENTS_FULL`].
pub(super) fn persist_placed_artboard(
    dir: &DesignDir,
    name: &str,
    html: &str,
    limit: usize,
    guard: impl Into<BoardWriteGuard>,
    mut canvas: CanvasState,
    canvas_warning: Option<String>,
) -> Result<(Artboard, Option<String>)> {
    check_artboard_html(html, limit)?;
    let guard = guard.into();
    let existed = dir.stat_file(name)?.is_some();
    if matches!(guard, BoardWriteGuard::Absent(_)) && existed {
        return Err(ARTBOARD_ALREADY_EXISTS.into());
    }
    // Placements of boards deleted outside Design never count against the cap.
    prune_stale_placements(dir, &mut canvas, Some(name))?;
    if canvas.boards.len() > MAX_ARTBOARDS {
        if !existed {
            return Err(PLACEMENTS_FULL.into());
        }
        let saved = write_artboard_restoring(dir, name, html, limit, guard)?;
        return Ok((saved, Some(PLACEMENTS_FULL_SAVED_UNPLACED.into())));
    }
    if !existed {
        check_new_artboard_capacity(dir)?;
    }
    guard.check(dir, name)?;
    check_canvas(&canvas)?;
    let canvas_bytes = encode_canvas(&canvas)?;
    sweep_stale_leftovers(dir);
    let plan = CanvasTransactionPlan::prepare(dir, canvas_warning)?;
    let mut targets = Vec::new();
    plan.push_targets(&mut targets, canvas_bytes.as_bytes());
    let transaction = if matches!(guard, BoardWriteGuard::Absent(_)) {
        dir.begin_create_artboard_transaction(&targets, name, html.as_bytes())?
    } else {
        targets.push(TransactionTarget::replace(name, html.as_bytes()));
        dir.begin_targets_transaction(&targets)?
    };
    let mut saved = None;
    dir.run_transaction_with_artboard(transaction, Some(name), || {
        // Publish canvas ownership before creating a new board so a live board never
        // appears unattributed; both files commit or roll back under one journal.
        plan.write_files(dir, canvas_bytes.as_bytes())?;
        saved = Some(write_artboard_in(
            dir,
            name,
            html,
            limit,
            guard,
        )?);
        Ok(())
    })?;
    let mut saved = saved.ok_or("The artboard was not saved.")?;
    saved.placement = canvas.boards.remove(name);
    Ok((saved, plan.warning))
}
