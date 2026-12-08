//! Studio canvas saves: the full save (Reset layout) and placement deltas. Board ownership
//! never comes from the client.
use super::*;

#[cfg(test)]
pub(in crate::design) fn canvas_save(root: &Path, canvas: &CanvasState) -> Result<()> {
    let revision = canvas_revision(root)?;
    with_checkout_lock(root, || {
        canvas_save_checked(root, canvas, Some(revision)).map(drop)
    })
}

/// A full canvas save from the Studio (Reset layout while `canvas.json` is corrupt). It is
/// the explicit recovery: an unreadable `canvas.json` is backed up to [`CANVAS_BACKUP`]
/// first, and the returned warning names it. Board ownership never comes from the caller
/// (see [`with_stored_owners`]).
pub(in crate::design) fn canvas_save_checked(
    root: &Path,
    canvas: &CanvasState,
    expected_modified: Option<u64>,
) -> Result<CanvasSaveResult> {
    let dir = design_dir_for_write(root, true)?.ok_or("Could not create the design folder.")?;
    check_snapshot_revision(
        expected_modified,
        canvas_file_revision(Some(&dir))?,
        "Canvas",
    )?;
    check_canvas(canvas)?;
    let live = live_artboard_names(&dir)?;
    for name in canvas.boards.keys() {
        if live.binary_search(name).is_err() {
            return Err(format!("Artboard {name} no longer exists."));
        }
    }
    let (stored, canvas_warning) = canvas_for_write_in(Some(&dir))?;
    let mut canvas = with_stored_owners(Some(&dir), &stored, canvas)?;
    sweep_stale_leftovers(&dir);
    prune_stale_placements(&dir, &mut canvas, None)?;
    check_canvas(&canvas)?;
    let text = encode_canvas(&canvas)?;
    let ((), warning) = write_canvas_restoring(&dir, text.as_bytes(), canvas_warning, || Ok(()))?;
    Ok(CanvasSaveResult {
        modified: canvas_file_revision(Some(&dir))?,
        warning,
        changed: true,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasSaveResult {
    pub modified: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Whether `canvas.json` was written; a no-op save emits no `design-changed`.
    #[serde(skip)]
    pub changed: bool,
}

/// Migrate placements after an external case-only rename. Exact keys for distinct live
/// files stay separate, and an owned placement wins over an ownerless duplicate.
pub(in crate::design) fn canonicalize_canvas_keys(
    dir: &DesignDir,
    canvas: &mut CanvasState,
) -> Result<()> {
    let live = live_artboard_names(dir)?;
    let mut by_case = BTreeMap::new();
    for name in &live {
        by_case.entry(name.to_ascii_lowercase()).or_insert(name);
    }
    for (name, placement) in std::mem::take(&mut canvas.boards) {
        if live.binary_search(&name).is_ok() {
            merge_placement(&mut canvas.boards, name, placement, true);
        } else if let Some(&canonical) = by_case.get(&name.to_ascii_lowercase()) {
            merge_placement(&mut canvas.boards, canonical.clone(), placement, false);
        } else {
            canvas.boards.insert(name, placement);
        }
    }
    Ok(())
}

fn merge_placement(
    boards: &mut BTreeMap<String, BoardPlacement>,
    name: String,
    placement: BoardPlacement,
    exact: bool,
) {
    match boards.entry(name) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(placement);
        }
        std::collections::btree_map::Entry::Occupied(mut slot) => {
            let owned = placement.session_id.is_some();
            let prior_owned = slot.get().session_id.is_some();
            if (owned && !prior_owned) || (exact && owned == prior_owned) {
                slot.insert(placement);
            }
        }
    }
}

/// The canvas a full save stores. A client-supplied `sessionId` is always ignored: Studio
/// placement saves never set, clear, reassign or spoof a board's thread. Only a write that
/// creates a board stamps one (an agent write, or a Studio `design_write` with `place`, with
/// the thread it runs for). Each board
/// in the payload takes its owner from the stored, readable `canvas.json`; a stored owned
/// placement that the payload omits is kept while its board is still on disk, as a null
/// delta keeps it. An unreadable `canvas.json` has no recoverable owners, so none survive.
fn with_stored_owners(
    dir: Option<&DesignDir>,
    stored: &CanvasState,
    canvas: &CanvasState,
) -> Result<CanvasState> {
    let mut stored = stored.clone();
    let mut canvas = canvas.clone();
    for placement in canvas.boards.values_mut() {
        placement.session_id = None;
    }
    if let Some(dir) = dir {
        canonicalize_canvas_keys(dir, &mut stored)?;
        canonicalize_canvas_keys(dir, &mut canvas)?;
    }
    for (name, placement) in stored.boards {
        if placement.session_id.is_none() {
            continue;
        }
        match canvas.boards.entry(name) {
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                slot.get_mut().session_id = placement.session_id;
            }
            std::collections::btree_map::Entry::Vacant(slot) => {
                if dir.is_some_and(|dir| dir.stat_file(slot.key()).ok().flatten().is_some()) {
                    slot.insert(placement);
                }
            }
        }
    }
    canvas.corrupt = false;
    Ok(canvas)
}

/// Missing fields preserve their stored values; null clears optional fields. A
/// `sessionId` field is ignored: only writes that create a board attribute it to a thread.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardPlacementPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::design) default_x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::design) default_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Box<BoardPlacementPatch>>,
    #[serde(
        default,
        rename = "expectedAbsent",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_absent: Option<bool>,
    #[serde(flatten)]
    pub(in crate::design) fields: serde_json::Map<String, Value>,
}
pub(in crate::design) type PlacementUpdates =
    BTreeMap<String, Option<BoardPlacementPatch>>;

#[cfg(test)]
pub(in crate::design) fn canvas_save_delta(root: &Path, updates: &PlacementUpdates) -> Result<()> {
    with_checkout_lock(root, || {
        canvas_save_delta_unlocked(root, updates, None).map(drop)
    })
}

/// Applies UI placement deltas. While `canvas.json` is unreadable and boards exist on
/// disk, a delta is refused rather than replacing the file with an unowned canvas (see
/// [`plan_canvas_write`]); with no boards on disk the damaged file is backed up first.
/// Without a design folder nothing can be placed, so nothing is written.
pub(in crate::design) fn canvas_save_delta_unlocked(
    root: &Path,
    updates: &PlacementUpdates,
    expected_modified: Option<u64>,
) -> Result<CanvasSaveResult> {
    let dir = design_dir_for_write(root, false)?;
    if expected_modified.is_some() {
        check_snapshot_revision(
            expected_modified,
            canvas_file_revision(dir.as_ref())?,
            "Canvas",
        )?;
    }
    let no_change = || {
        Ok(CanvasSaveResult {
            modified: canvas_file_revision(dir.as_ref())?,
            warning: None,
            changed: false,
        })
    };
    let (mut canvas, canvas_warning) = canvas_for_write_in(dir.as_ref())?;
    let live = dir
        .as_ref()
        .map(live_artboard_names)
        .transpose()?
        .unwrap_or_default();
    if let Some(warning) = canvas_warning.as_ref().filter(|_| !live.is_empty()) {
        return Err(format!(
            "canvas.json is unreadable, so board placements cannot be saved without \
             losing which thread owns each board ({warning}). Use Reset layout in Design Studio \
             to replace it (that keeps the unreadable file as {DIR}/{CANVAS_BACKUP} and \
             clears thread attribution that cannot be recovered), or repair \
             {DIR}/canvas.json by hand."
        ));
    }
    for requested in updates.keys() {
        if artboard_name(requested)? != *requested {
            return Err("Invalid canvas placement.".into());
        }
    }
    let renamed_target = |name: &String| {
        if live.binary_search(name).is_ok() {
            return None;
        }
        live.iter().find(|file| file.eq_ignore_ascii_case(name))
    };
    if !updates.is_empty() && updates.keys().all(|name| renamed_target(name).is_some()) {
        return no_change();
    }
    if let Some(dir) = &dir {
        for name in updates.keys() {
            // A surviving sibling with its own placement takes precedence. Otherwise
            // this may be the only stored placement for a board renamed outside Studio.
            if renamed_target(name).is_some_and(|live| canvas.boards.contains_key(live)) {
                canvas.boards.remove(name);
            }
        }
        canonicalize_canvas_keys(dir, &mut canvas)?;
    }
    for (name, patch) in updates {
        if renamed_target(name).is_some() {
            continue;
        }
        let live_file = live.binary_search(name).is_ok();
        let Some(patch) = patch else {
            // A null never strips the owner of a board still on disk: only agent writes
            // attribute boards, and the UI must not clear that attribution.
            let owned = canvas
                .boards
                .get(name)
                .is_some_and(|placement| placement.session_id.is_some());
            if !(owned && live_file) {
                canvas.boards.remove(name);
            }
            continue;
        };
        if [patch.default_x, patch.default_y]
            .into_iter()
            .flatten()
            .any(|coordinate| !coordinate.is_finite())
        {
            return Err("Invalid canvas placement.".into());
        }
        let current = canvas
            .boards
            .get(name)
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| e.to_string())?;
        if patch.expected_absent == Some(true) && current.is_some() {
            return Err("Canvas placement conflict: this field changed since the edit.".into());
        }
        if let Some(expected) = &patch.expected {
            for (field, value) in &expected.fields {
                let matches = current.as_ref().is_some_and(|placement| {
                    let prior = &placement[field];
                    match field.as_str() {
                        "x" | "y" | "width" if value.is_number() => {
                            prior.as_f64() == value.as_f64()
                        }
                        "auto" => {
                            prior.as_bool().unwrap_or(false) == value.as_bool().unwrap_or(false)
                        }
                        "x" | "y" | "width" | "group" | "theme" | "sessionId" => prior == value,
                        _ => false,
                    }
                });
                if !matches {
                    return Err(
                        "Canvas placement conflict: this field changed since the edit.".into(),
                    );
                }
            }
        }
        let mut merged = current.unwrap_or_else(
            || json!({"x": patch.default_x.unwrap_or(0.0), "y": patch.default_y.unwrap_or(0.0)}),
        );
        // The stored owner always survives: UI deltas may move or restyle a board,
        // but never reassign or clear the thread it belongs to.
        if let Value::Object(fields) = &mut merged {
            fields.extend(
                patch
                    .fields
                    .iter()
                    .filter(|(field, _)| field.as_str() != "sessionId")
                    .map(|(field, value)| (field.clone(), value.clone())),
            );
            // A move or resize is the user's choice: a later repack leaves the board alone.
            let moved = ["x", "y", "width"]
                .iter()
                .any(|field| patch.fields.contains_key(*field));
            if moved && !patch.fields.contains_key("auto") {
                fields.insert("auto".into(), Value::Bool(false));
            }
        }
        let placement = serde_json::from_value(merged).map_err(|e| e.to_string())?;
        check_placement(name, &placement)?;
        if live_file {
            canvas.boards.insert(name.clone(), placement);
        }
    }
    // Every update was validated above; with no design folder none could place a board.
    let Some(dir) = dir.as_ref() else {
        return no_change();
    };
    prune_stale_placements(dir, &mut canvas, None)?;
    check_canvas(&canvas)?;
    let text = encode_canvas(&canvas)?;
    // A delta that changes nothing leaves canvas.json (and its revision) alone.
    if canvas_warning.is_none() && canvas_unchanged(dir, &canvas, &text)? {
        return no_change();
    }
    let ((), warning) = write_canvas_restoring(dir, text.as_bytes(), canvas_warning, || Ok(()))?;
    Ok(CanvasSaveResult {
        modified: canvas_file_revision(Some(dir))?,
        warning,
        changed: true,
    })
}

/// Whether writing `text` (the encoded `canvas`) would leave canvas.json as it is: the
/// same bytes, or no file and no placements.
fn canvas_unchanged(dir: &DesignDir, canvas: &CanvasState, text: &str) -> Result<bool> {
    Ok(match dir.read_bounded(CANVAS_FILE, MAX_SYSTEM)? {
        Some(current) => current == text,
        None => canvas.boards.is_empty(),
    })
}
