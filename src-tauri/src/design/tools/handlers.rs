//! One handler per design tool, dispatched by [`tool_unlocked`]. The caller holds the
//! checkout lock.
use crate::checkout::{checkout_token, recheck_live_checkout};
use crate::design::{
    artboard_name, audit, Artboard, COMMENTS, DIR, MAX_COMMENTS, MAX_COMMENTS_FILE,
    MAX_PATCHED_ARTBOARD, MAX_TOOL_ARTBOARD, Result,
};
use crate::design::board_write::{
    persist_placed_artboard, write_artboard_restoring, BoardWriteGuard,
};
use crate::design::artboards::{
    artboard_snapshot_in, check_artboard_html, check_artboard_revision,
    list_reporting_overflow_unlocked, read_revisioned_unlocked, require_artboard_revision,
    write_board_name, ARTBOARDS_OVERFLOW,
};
use crate::design::canvas::{
    canonicalize_canvas_keys, canvas_for_write, canvas_for_write_in, plan_canvas_write, BoardTheme,
    CanvasState, CanvasWrite,
};
use crate::design::comments::{
    comments_snapshot_unlocked, missing_comment, normalized_comment, resolve_unlocked,
    stored_revision, update_comments_checked_unlocked, Comment, Status,
};
use crate::design::design_doc::{
    check_design_doc_save_unlocked, read_design_doc_unlocked, record_design_doc_write,
    write_design_doc_with_baseline_unlocked, DESIGN_DOC_FILE,
};
use crate::design::fs::{design_dir_for_write, open_design_dir_read, DesignDir};
use crate::design::ipc::system_extract_unlocked;
use crate::design::patch::{audit_summary, patch_html};
use crate::design::placement::allocate_placement;
use crate::design::system::{
    apply_design_doc, system_read_in, system_read_unlocked, system_save_partial_unlocked,
    SYSTEM_UNVERIFIED_CONFLICT,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use super::{
    blind_overwrite_error, check_write_placement_args, hidden_character_report,
    refuse_blind_overwrite, with_foreign_owner_redacted, with_foreign_owners_redacted,
    ARTBOARD_PROVENANCE_NOTE,
    COMMENTS_PROVENANCE_NOTE, ExpectedDesignDocRevision, ExpectedRevision, HIDDEN_HTML_WARNING,
    ORIGIN_UNKNOWN, REPLIES_UNVERIFIED, SYSTEM_PROVENANCE_NOTE, UNCONFIRMED_PHONE_PIN_NOTE,
    UNCONFIRMED_PHONE_REOPEN_NOTE, UNCONFIRMED_PHONE_REPLY_NOTE,
    WorkerScope,
};

pub(in crate::design) fn tool_unlocked(
    root: &Path,
    name: &str,
    args: &Value,
    session_id: Option<&str>,
) -> Result<Value> {
    tool_unlocked_reporting(root, name, args, session_id, None, &mut false)
}

pub(in crate::design) fn tool_unlocked_reporting(
    root: &Path,
    name: &str,
    args: &Value,
    session_id: Option<&str>,
    scope: Option<&WorkerScope>,
    any_committed: &mut bool,
) -> Result<Value> {
    // Every tool that may change the design folder honours `expected_checkout` (the
    // `checkout_id` of the read the agent acted on), so a change never lands in a checkout
    // the agent has not read (a worktree switch, a different branch).
    if matches!(
        name,
        "pandacode_design_write"
            | "pandacode_design_patch"
            | "pandacode_design_system"
            | "pandacode_design_resolve"
    ) {
        if let Some(expected) = args["expected_checkout"].as_str() {
            recheck_live_checkout(root, expected)?;
        }
    }
    match name {
        "pandacode_design_resolve" => resolve_tool(root, args, scope),
        "pandacode_design_list" => list_tool(root, session_id),
        "pandacode_design_system" => system_tool(root, args, any_committed),
        "pandacode_design_write" => write_tool(root, args, session_id, scope),
        "pandacode_design_patch" => patch_tool(root, args, session_id, scope),
        "pandacode_design_inspect" => inspect_tool(root, args),
        "pandacode_design_comments" => comments_tool(root, args),
        _ => Err("Unknown PandaCode tool.".into()),
    }
}

/// The trimmed, non-empty text argument `key`.
fn text(args: &Value, key: &str) -> Option<String> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The `expected_modified` (or `expectedModified`) argument.
fn expected_revision(args: &Value) -> Result<Option<u64>> {
    ExpectedRevision::deserialize(args)
        .map(|args| args.expected_modified)
        .map_err(|e| e.to_string())
}

/// The `expected_design_doc_modified` (or `expectedDesignDocModified`) argument.
fn expected_design_doc_revision(args: &Value) -> Result<Option<u64>> {
    ExpectedDesignDocRevision::deserialize(args)
        .map(|args| args.expected_design_doc_modified)
        .map_err(|e| e.to_string())
}

/// `pandacode_design_resolve`: marks a comment resolved, with an optional note.
fn resolve_tool(root: &Path, args: &Value, scope: Option<&WorkerScope>) -> Result<Value> {
    let id = args["id"].as_str().unwrap_or_default().trim();
    let note = args["note"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (resolved, modified) = if let Some(scope) = scope.filter(|scope| !scope.may_resolve_any_comment()) {
        // Authorize the board from the same comment snapshot that is being edited.
        let resolved = update_comments_checked_unlocked(root, None, None, |comments| {
            let found = comments
                .iter_mut()
                .find(|comment| comment.id == id)
                .ok_or_else(|| missing_comment(id))?;
            scope.require_board(&found.artboard)?;
            found.status = Status::Resolved;
            found.status_connect_access = None;
            if let Some(note) = note {
                found.note = Some(note.to_owned());
                found.note_trusted = Some(true);
            }
            *found = normalized_comment(found.clone());
            Ok(found.clone())
        })?;
        let dir = open_design_dir_read(root)?;
        (resolved, stored_revision(dir.as_ref(), COMMENTS, MAX_COMMENTS_FILE)?)
    } else {
        resolve_unlocked(root, id, note.map(str::to_owned))?
    };
    Ok(json!({
        "resolved": {
            "id": resolved.id,
            "status": resolved.status,
            "modified": modified,
            "replyCount": resolved.replies.len(),
        },
        "source": "checkout",
        "note": COMMENTS_PROVENANCE_NOTE,
    }))
}

/// `pandacode_design_list`: artboards, canvas, comment count and a token summary.
fn list_tool(root: &Path, session_id: Option<&str>) -> Result<Value> {
    let checkout_id = checkout_token(root)?;
    let (canvas, canvas_warning) = canvas_for_write(root)?;
    let canvas = with_foreign_owners_redacted(canvas, session_id);
    // A damaged comments.json, canvas.json or tokens.json never fails the listing;
    // each read reports a fixed warning instead.
    let mut warnings: Vec<String> = canvas_warning
        .into_iter()
        .chain(canvas.warning.clone())
        .collect();
    let comments = comments_snapshot_unlocked(root)?;
    warnings.extend(comments.warning);
    let open = comments
        .comments
        .iter()
        .filter(|c| c.status == Status::Open)
        .count();
    let system = system_read_unlocked(root)?;
    warnings.extend(system.warning.iter().cloned());
    warnings.extend(system.design_doc_warning.iter().cloned());
    let (artboards, overflow) = list_reporting_overflow_unlocked(root)?;
    if overflow {
        warnings.push(ARTBOARDS_OVERFLOW.into());
    }
    recheck_live_checkout(root, &checkout_id)?;
    Ok(json!({
        "checkout_id": checkout_id,
        "folder": DIR,
        "artboards": artboards,
        "canvas": canvas,
        "warnings": warnings,
        "hasSystem": system.has_system,
        "systemModified": system.modified,
        "systemUnverified": system.unverified,
        "hasDesignDoc": system.has_design_doc,
        "designDocModified": system.design_doc_modified,
        "designDocValid": system.design_doc_valid,
        "warning": system.warning,
        "tokens": {
            "name": system.tokens.name,
            "version": system.tokens.version,
            "fonts": system.tokens.fonts,
            "colors": system.tokens.colors
        },
        "openComments": open,
        "source": "checkout",
        "note": SYSTEM_PROVENANCE_NOTE
    }))
}

/// `pandacode_design_system`: reads, writes or extracts the design system.
fn system_tool(root: &Path, args: &Value, any_committed: &mut bool) -> Result<Value> {
    let action = args["action"].as_str();
    let payload = match action {
        Some("read") => system_read_unlocked(root)?,
        Some("extract") => {
            let overwrite = args["overwrite"].as_bool().unwrap_or(false);
            let expected_modified = expected_revision(args)?;
            if overwrite {
                refuse_blind_system_write(root, expected_modified)?;
            }
            system_extract_unlocked(root, overwrite, expected_modified)?
        }
        Some("write") => {
            let tokens = args
                .get("tokens")
                .filter(|value| !value.is_null())
                .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
                .transpose()?;
            let rules = args
                .get("rules")
                .filter(|value| !value.is_null())
                .map(|value| value.as_str().ok_or("Design rules must be text."))
                .transpose()?;
            let design_doc = match (
                args.get("designDoc").filter(|value| !value.is_null()),
                args.get("design_doc").filter(|value| !value.is_null()),
            ) {
                (Some(_), Some(_)) => {
                    return Err("Supply either designDoc or design_doc, not both.".into());
                }
                (Some(value), None) | (None, Some(value)) => {
                    Some(value.as_str().ok_or("DESIGN.md content must be text.")?)
                }
                (None, None) => None,
            };
            if tokens.is_none() && rules.is_none() && design_doc.is_none() {
                return Err(SYSTEM_WRITE_NEEDS_CONTENT.into());
            }
            let expected_modified = expected_revision(args)?;
            let expected_design_doc_modified = expected_design_doc_revision(args)?;
            let replacement = design_doc
                .map(|doc| {
                    check_design_doc_save_unlocked(root, doc, expected_design_doc_modified, true, false)
                        .map(|baseline| (doc, baseline))
                })
                .transpose()?;
            if tokens.is_some() || rules.is_some() {
                refuse_blind_system_write(root, expected_modified)?;
                let mut saved = system_save_partial_unlocked(
                    root, tokens, rules, expected_modified, any_committed,
                )?;
                let doc = match replacement {
                    Some((doc, baseline)) => {
                        let snapshot = write_design_doc_with_baseline_unlocked(root, doc, baseline)?;
                        if let Ok(tok) = checkout_token(root) {
                            record_design_doc_write(
                                &tok,
                                &snapshot.content,
                                snapshot.modified,
                                crate::storage::now(),
                            );
                        }
                        snapshot
                    }
                    None => read_design_doc_unlocked(root)?,
                };
                apply_design_doc(&mut saved, doc);
                saved
            } else {
                let (doc, baseline) = replacement.ok_or(SYSTEM_WRITE_NEEDS_CONTENT)?;
                let doc_snapshot = write_design_doc_with_baseline_unlocked(root, doc, baseline)?;
                let tok = checkout_token(root)?;
                record_design_doc_write(
                    &tok,
                    &doc_snapshot.content,
                    doc_snapshot.modified,
                    crate::storage::now(),
                );
                *any_committed = true;
                let dir = open_design_dir_read(root)?;
                let mut saved = system_read_in(dir.as_ref())?;
                saved.checkout_id = Some(tok);
                apply_design_doc(&mut saved, doc_snapshot);
                saved
            }
        }
        _ => return Err("Choose read, write or extract.".into()),
    };
    let mut result = serde_json::to_value(payload).map_err(|e| e.to_string())?;
    result["checkout_id"] = json!(checkout_token(root)?);
    result["designDocPath"] = json!(DESIGN_DOC_FILE);
    result["source"] = json!("checkout");
    result["note"] = json!(SYSTEM_PROVENANCE_NOTE);
    Ok(result)
}

/// Refusal for a `pandacode_design_system` write that supplies nothing to save.
pub(in crate::design) const SYSTEM_WRITE_NEEDS_CONTENT: &str =
    "Supply tokens, rules, or designDoc to write the design system.";

/// Why an agent's write (or overwrite extract) of an existing design system without
/// `expected_modified` is refused, naming the current revision: as with a board
/// ([`blind_overwrite_error`]), the agent has not seen the latest foundations (the user may
/// have just saved them in the Studio).
pub(in crate::design) fn blind_system_write_error(current: u64) -> String {
    format!(
        "The design system already exists. Read it first (pandacode_design_system read), then \
         pass expected_modified: {current} (its current revision; `modified` from the system \
         read, or `systemModified` from pandacode_design_list) to change it."
    )
}

/// Refuses an agent's blind write over an existing or unverified design system. The Studio's
/// own saves pass the revision they loaded (or explicit `repair_unverified: true`) and never
/// come through here.
fn refuse_blind_system_write(root: &Path, expected_modified: Option<u64>) -> Result<()> {
    let current = system_read_unlocked(root)?;
    if current.unverified {
        return Err(SYSTEM_UNVERIFIED_CONFLICT.into());
    }
    if expected_modified.is_some() || !current.has_system {
        return Ok(());
    }
    Err(blind_system_write_error(current.modified))
}

/// Most numbered names [`free_board_name`] tries before giving up on a suggestion.
const MAX_SUGGESTED_SUFFIX: usize = 999;

/// Why an agent may not write or patch `name`: another thread created it. Board names are
/// flat per checkout, so without this a second thread designing "home" would overwrite the
/// first thread's board. `suggestion` is a free name to write instead, when one was found.
pub(in crate::design) fn foreign_board_error(name: &str, suggestion: Option<&str>) -> String {
    let instead = suggestion.map_or_else(
        || "Write your board under a new name".to_owned(),
        |free| format!("Write your board under a new name (for example {free})"),
    );
    format!(
        "Artboard '{name}' belongs to another thread, so this thread cannot write or patch it. \
         {instead}, or ask the user whether that board should change; they can edit it in \
         the Design Studio."
    )
}

/// Loads the placements used to authorize an agent edit. Migrate case-only renames
/// before looking up owners, just as a placement save does.
fn canvas_for_agent_board(dir: &DesignDir, existed: bool) -> Result<(CanvasState, Option<String>)> {
    const UNREADABLE: &str =
        "canvas.json is unreadable, so artboard ownership cannot be verified. \
         Use Reset layout in Design Studio or repair the file by hand, then try again.";
    let (mut canvas, warning) = canvas_for_write_in(Some(dir)).map_err(|error| {
        if existed {
            format!("{UNREADABLE} ({error})")
        } else {
            error
        }
    })?;
    if existed && canvas.corrupt {
        return Err(UNREADABLE.into());
    }
    canonicalize_canvas_keys(dir, &mut canvas)?;
    Ok((canvas, warning))
}

/// Refuses an agent edit when the board's canonical placement names another thread.
fn refuse_foreign_board(
    dir: &DesignDir,
    canvas: &CanvasState,
    name: &str,
    session_id: Option<&str>,
) -> Result<()> {
    let owner = canvas
        .boards
        .get(name)
        .and_then(|placement| placement.session_id.as_deref());
    match owner {
        Some(owner) if Some(owner) != session_id => Err(foreign_board_error(
            name,
            free_board_name(dir, canvas, name)?.as_deref(),
        )),
        _ => Ok(()),
    }
}

/// The first `<stem>-N.html` (N from 2) that names neither a file in the design folder nor a
/// placement, compared case-insensitively, with the stem shortened to keep the name valid.
fn free_board_name(dir: &DesignDir, canvas: &CanvasState, name: &str) -> Result<Option<String>> {
    let taken: Vec<String> = dir
        .names()?
        .into_iter()
        .chain(canvas.boards.keys().cloned())
        .map(|taken| taken.to_ascii_lowercase())
        .collect();
    let stem = name.strip_suffix(".html").unwrap_or(name);
    Ok((2..=MAX_SUGGESTED_SUFFIX).find_map(|n| {
        let suffix = format!("-{n}");
        let keep = stem.len().min(64usize.saturating_sub(suffix.len()));
        let candidate = format!("{}{suffix}.html", stem[..keep].trim_end_matches('.'));
        let free = artboard_name(&candidate).as_deref() == Ok(candidate.as_str())
            && !taken.contains(&candidate.to_ascii_lowercase());
        free.then_some(candidate)
    }))
}

/// `pandacode_design_write`: saves a board and, when asked or new, its placement.
fn write_tool(
    root: &Path,
    args: &Value,
    session_id: Option<&str>,
    scope: Option<&WorkerScope>,
) -> Result<Value> {
    let requested = artboard_name(&text(args, "name").unwrap_or_default())?;
    let expected_modified = expected_revision(args)?;
    check_write_placement_args(args, text(args, "group").as_deref())?;
    let updates_metadata = ["group", "theme", "width"]
        .iter()
        .any(|k| args.get(k).is_some());
    let html = args["html"].as_str().unwrap_or_default();
    // Refusals that need no folder come before it is created, so none is left behind.
    check_artboard_html(html, MAX_TOOL_ARTBOARD)?;
    let theme: Option<BoardTheme> = args
        .get("theme")
        .map(|theme| serde_json::from_value(theme.clone()).map_err(|e| e.to_string()))
        .transpose()?;
    let dir = match design_dir_for_write(root, false)? {
        Some(dir) => dir,
        None => {
            // No folder means no board yet: a revision can only be a conflict.
            require_artboard_revision(None, expected_modified)?;
            design_dir_for_write(root, true)?.ok_or("Could not create the design folder.")?
        }
    };
    let name = write_board_name(&dir, &requested, expected_modified)?;
    if let Some(scope) = scope {
        scope.require_board(&name)?;
    }
    let existed = dir.stat_file(&name)?.is_some();
    #[cfg(test)]
    super::super::tests::after_tool_existence_check();
    let (mut canvas, canvas_warning) = canvas_for_agent_board(&dir, existed)?;
    if existed {
        refuse_foreign_board(&dir, &canvas, &name, session_id)?;
    }
    if existed && expected_modified.is_none() {
        return Err(refuse_blind_overwrite(&dir, &name)?);
    }
    let system = system_read_in(Some(&dir))?;
    // A new board under a stale placement (its file was deleted outside
    // Design) belongs to this thread, or to none when there is no thread.
    let claims_stale = !existed;
    let places = updates_metadata || claims_stale || !canvas.boards.contains_key(&name);
    // A new board can be saved unplaced when an unreadable canvas must be kept for repair.
    let canvas_write = if places {
        check_artboard_revision(Some(&dir), &name, expected_modified)?;
        plan_canvas_write(&dir, canvas_warning)?
    } else {
        CanvasWrite::Save(canvas_warning)
    };
    let (places, mut canvas_warning) = match canvas_write {
        CanvasWrite::Save(warning) => (places, warning),
        CanvasWrite::Keep(warning) => (false, Some(warning)),
    };
    // A board the check above found absent stays absent through publication: the create-only
    // guard journals it as absent and publishes with no-replace, so an editor saving the same
    // name in between keeps their file and this write is refused, rather than the journal
    // adopting the editor's file as the original and replacing it without a revision.
    let guard = if existed {
        BoardWriteGuard::Revision(expected_modified)
    } else {
        BoardWriteGuard::Absent(expected_modified)
    };
    let saved = if places {
        let width = args["width"].as_f64();
        if claims_stale {
            canvas
                .boards
                .retain(|board, _| !board.eq_ignore_ascii_case(&name));
        }
        let mut placement = match canvas.boards.get(&name) {
            Some(placement) => placement.clone(),
            None => allocate_placement(&dir, &mut canvas, &name, html, width, None)?,
        };
        // Only a board this write creates is attributed to the thread.
        if claims_stale {
            placement.session_id = session_id.map(str::to_owned);
        }
        if let Some(group) = text(args, "group") {
            placement.group = Some(group);
        }
        if width.is_some() {
            // A resize is a deliberate layout choice: a repack leaves it alone.
            placement.width = width;
            placement.auto = false;
        }
        if let Some(theme) = theme {
            placement.theme = Some(theme);
        }
        canvas.boards.insert(name.clone(), placement);
        let (saved, warning) = persist_placed_artboard(
            &dir,
            &name,
            html,
            MAX_TOOL_ARTBOARD,
            guard,
            canvas,
            canvas_warning,
        )?;
        canvas_warning = warning;
        saved
    } else {
        write_artboard_restoring(&dir, &name, html, MAX_TOOL_ARTBOARD, guard)?
    };
    #[cfg(test)]
    super::super::tests::after_tool_publication();
    // Updating another thread's board must not reveal that thread's raw id.
    let saved = Artboard {
        placement: saved
            .placement
            .map(|placement| with_foreign_owner_redacted(placement, session_id)),
        ..saved
    };
    // The board is published: audit the markup just written against the tokens read
    // above, never a fresh disk read whose failure would report a saved board as failed.
    let audit = audit_summary(&name, html, &system.tokens);
    let warnings: Vec<_> = canvas_warning.into_iter().chain(system.warning).collect();
    Ok(json!({
        "saved": saved,
        "audit": audit,
        "warning": (!warnings.is_empty()).then(|| warnings.join("\n")),
        "source": "checkout",
        "note": ARTBOARD_PROVENANCE_NOTE,
    }))
}

/// `pandacode_design_patch`: applies surgical edits to an existing board.
fn patch_tool(
    root: &Path,
    args: &Value,
    session_id: Option<&str>,
    scope: Option<&WorkerScope>,
) -> Result<Value> {
    let requested = artboard_name(&text(args, "name").unwrap_or_default())?;
    let expected_modified = expected_revision(args)?;
    let dir = design_dir_for_write(root, false)?.ok_or("There are no artboards yet.")?;
    let name = write_board_name(&dir, &requested, expected_modified)?;
    if let Some(scope) = scope {
        scope.require_board(&name)?;
    }
    let (bytes, modified) = artboard_snapshot_in(&dir, &name)?
        .ok_or_else(|| format!("No artboard named {name}."))?;
    let (canvas, _) = canvas_for_agent_board(&dir, true)?;
    refuse_foreign_board(&dir, &canvas, &name, session_id)?;
    // Like an overwrite, a patch has to have seen the board's current content.
    if expected_modified.is_none() {
        return Err(blind_overwrite_error(&name, modified));
    }
    require_artboard_revision(Some(modified), expected_modified)?;
    let html = std::str::from_utf8(&bytes).map_err(|_| "Design files must be UTF-8 text.")?;
    let operations =
        serde_json::from_value(args["operations"].clone()).map_err(|e| e.to_string())?;
    let system = system_read_in(Some(&dir))?;
    let html = patch_html(html, operations)?;
    // Sweeps leftovers and puts the board back if the write fails after publishing.
    let saved = write_artboard_restoring(&dir, &name, &html, MAX_PATCHED_ARTBOARD, Some(modified))?;
    #[cfg(test)]
    super::super::tests::after_tool_publication();
    // Audited from the patched markup in hand, as in `write_tool`.
    let audit = audit_summary(&name, &html, &system.tokens);
    Ok(json!({
        "saved": saved,
        "audit": audit,
        "warning": system.warning,
        "source": "checkout",
        "note": ARTBOARD_PROVENANCE_NOTE,
    }))
}

/// `pandacode_design_inspect`: a board's audit, semantic tree or HTML.
fn inspect_tool(root: &Path, args: &Value) -> Result<Value> {
    // Every mode reports the board's `modified`, the revision a later write or patch
    // passes as `expected_modified`.
    let checkout_id = checkout_token(root)?;
    let (name, html, modified) =
        read_revisioned_unlocked(root, &text(args, "name").unwrap_or_default())?;
    let mode = args["mode"].as_str().unwrap_or("audit");
    let mut inspected = match mode {
        "html" => {
            let hidden = hidden_character_report(&html);
            let mut value = json!({"artboard": name, "html": html});
            if !hidden.is_empty() {
                value["hiddenCharacters"] = json!(hidden);
                value["warning"] = json!(HIDDEN_HTML_WARNING);
            }
            value
        }
        "tree" => json!({"artboard":name,"tree":audit::semantic_tree(&html)}),
        "audit" => serde_json::to_value(audit::audit(
            &name,
            &html,
            &system_read_unlocked(root)?.tokens,
        ))
        .map_err(|e| e.to_string())?,
        _ => return Err("Choose audit, tree or html.".into()),
    };
    recheck_live_checkout(root, &checkout_id)?;
    if let Value::Object(fields) = &mut inspected {
        fields.insert("checkout_id".into(), json!(checkout_id));
        fields.insert("modified".into(), json!(modified));
        // Markup, text, placements, and audit strings come from the checkout.
        fields.insert("source".into(), json!("checkout"));
        fields.insert("note".into(), json!(ARTBOARD_PROVENANCE_NOTE));
    }
    Ok(inspected)
}

/// A comment as the agent tools show it: its stored JSON (with `origin` or
/// `connectAccess`), marked [`ORIGIN_UNKNOWN`] when it carries neither and
/// [`REPLIES_UNVERIFIED`] when its replies are unsigned (`repliesTrusted: false`).
fn tool_comment_json(index: usize, comment: &Comment) -> Value {
    let mut value = json!(comment);
    value["index"] = json!(index);
    value["number"] = json!(index + 1);
    if comment.origin_unknown() {
        value["provenance"] = json!(ORIGIN_UNKNOWN);
    }
    if comment.note_trusted == Some(false) {
        value["noteProvenance"] = json!("note unverified: from file");
    }
    if !comment.replies_trusted {
        value["repliesProvenance"] = json!(REPLIES_UNVERIFIED);
    }
    let mut unconfirmed_reply = false;
    if let Some(replies) = value.get_mut("replies").and_then(Value::as_array_mut) {
        for (reply, json_reply) in comment.replies.iter().zip(replies) {
            let provenance = match reply.connect_access {
                Some(crate::design::ConnectAccess::Full) => "phone reply: confirmed (full access)",
                Some(crate::design::ConnectAccess::Control) => "phone reply: unconfirmed (control access)",
                Some(crate::design::ConnectAccess::View) => "phone reply: unconfirmed (view access)",
                None => continue,
            };
            unconfirmed_reply |= reply.connect_access != Some(crate::design::ConnectAccess::Full);
            json_reply["provenance"] = json!(provenance);
        }
    }
    if comment.unconfirmed_phone_pin() {
        value["unconfirmedPhonePin"] = json!(true);
    }
    if comment.unconfirmed_phone_reopen() {
        value["unconfirmedPhoneReopen"] = json!(true);
    }
    if unconfirmed_reply {
        value["unconfirmedPhoneReply"] = json!(true);
    }
    value
}

/// Keep room below the host's 128 KiB tool result cap.
const COMMENTS_PAGE_BYTES: usize = 96 * 1024;
/// Keep long discussions from consuming an entire list page.
const COMMENT_PAGE_BYTES: usize = 48 * 1024;

/// Keep the newest whole replies before the exclusive cursor, in stored order.
fn comment_page(index: usize, comment: &Comment, before: Option<usize>) -> Result<Value> {
    let total = comment.replies.len();
    let end = before.unwrap_or(total);
    if end > total {
        return Err("That reply cursor is no longer available. Refresh comments.".into());
    }
    let mut value = tool_comment_json(index, comment);
    let mut replies = match value.as_object_mut().unwrap().remove("replies") {
        Some(Value::Array(replies)) => replies,
        _ => Vec::new(),
    };
    replies.truncate(end);
    value["replyCount"] = json!(total);
    // Reserve the largest reply cursor metadata before measuring each whole reply.
    value["replyOffset"] = json!(100);
    value["nextBeforeReply"] = Value::Null;
    value["repliesTruncated"] = json!(false);
    let mut bytes = value.to_string().len() + r#","replies":[]"#.len();
    let mut start = end;
    for reply in replies.iter().rev() {
        let size = reply.to_string().len() + usize::from(start < end);
        if bytes + size > COMMENT_PAGE_BYTES {
            break;
        }
        bytes += size;
        start -= 1;
    }
    debug_assert!(end == 0 || start < end, "a validated reply fits on a fresh page");
    value["replies"] = Value::Array(replies.split_off(start));
    value["replyOffset"] = json!(start);
    value["nextBeforeReply"] = if start > 0 { json!(start) } else { Value::Null };
    value["repliesTruncated"] = json!(start > 0 || end < total);
    Ok(value)
}

/// Refusal for a `pandacode_design_comments` status other than open, resolved or all.
pub(in crate::design) const UNKNOWN_COMMENT_STATUS: &str =
    "Invalid argument: status must be open, resolved or all.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentsPage {
    after_index: Option<usize>,
    limit: Option<usize>,
    comment_id: Option<String>,
    before_reply: Option<usize>,
    expected_comments_modified: Option<u64>,
}

/// `pandacode_design_comments`: comments filtered by status (`open` by default). Any other
/// status is refused rather than read as resolved. Each comment carries its checkout-wide
/// `index`, its position in `comments.json` across every status and board (the numbering
/// the Studio and Connect use), and `number`, the `index + 1` they show as "comment N", so
/// the agent can map a person's "comment 3" even when the status filter hides others.
fn comments_tool(root: &Path, args: &Value) -> Result<Value> {
    let want = text(args, "status").unwrap_or_else(|| "open".into());
    if !matches!(want.as_str(), "open" | "resolved" | "all") {
        return Err(UNKNOWN_COMMENT_STATUS.into());
    }
    let page = CommentsPage::deserialize(args).map_err(|_| "Invalid comments page.")?;
    let limit = page.limit.unwrap_or(MAX_COMMENTS);
    if !(1..=MAX_COMMENTS).contains(&limit) || page.before_reply.is_some_and(|index| index > 100) {
        return Err("Invalid comments page cursor or limit.".into());
    }
    if page.comment_id.is_some() && (page.after_index.is_some() || page.limit.is_some()) {
        return Err("Use commentId separately from afterIndex and limit.".into());
    }
    if page.comment_id.is_none() && page.before_reply.is_some() {
        return Err("beforeReply requires commentId.".into());
    }
    let mut snapshot = comments_snapshot_unlocked(root)?;
    let modified = snapshot.modified;
    if page.expected_comments_modified.is_some_and(|expected| expected != modified) {
        return Err("Comments changed since you last read them. Refresh comments.".into());
    }
    let warning = snapshot.warning.take();
    let mut indexed = snapshot.into_indexed_comments();
    let (comments, has_more) = if let Some(id) = &page.comment_id {
        let (index, comment) = indexed.find(|(_, comment)| comment.id == *id)
            .ok_or_else(|| missing_comment(id))?;
        (vec![comment_page(index, &comment, page.before_reply)?], false)
    } else {
        let candidates: Vec<_> = indexed
            .filter(|(_, c)| want == "all" || (want == "open") == (c.status == Status::Open))
            .collect();
        let start = match page.after_index {
            Some(after) => candidates.iter().position(|(index, _)| *index == after)
                .ok_or("That comment cursor is no longer available. Refresh comments.")? + 1,
            None => 0,
        };
        let remaining = candidates.len() - start;
        let mut admitted = Vec::new();
        // Leave room for the envelope, the fixed provenance notes, and a recovery warning.
        let mut bytes = 2048;
        for (index, comment) in candidates.into_iter().skip(start).take(limit) {
            let value = comment_page(index, &comment, None)?;
            bytes += usize::from(!admitted.is_empty()) + value.to_string().len();
            if bytes > COMMENTS_PAGE_BYTES {
                break;
            }
            admitted.push(value);
        }
        let has_more = admitted.len() < remaining;
        (admitted, has_more)
    };
    let next = if has_more { comments.last().map(|value| &value["index"]) } else { None };
    let mut result = json!({
        "comments": comments,
        "modified": modified,
        "truncated": has_more || comments.iter().any(|value| value["repliesTruncated"] == true),
        "hasMore": has_more,
        "nextAfterIndex": next,
        "source": "checkout",
        "note": COMMENTS_PROVENANCE_NOTE,
    });
    for (flag, field, note) in [
        ("unconfirmedPhonePin", "phonePinNote", UNCONFIRMED_PHONE_PIN_NOTE),
        ("unconfirmedPhoneReopen", "phoneReopenNote", UNCONFIRMED_PHONE_REOPEN_NOTE),
        ("unconfirmedPhoneReply", "phoneReplyNote", UNCONFIRMED_PHONE_REPLY_NOTE),
    ] {
        if comments.iter().any(|comment| comment[flag] == true) {
            result[field] = json!(note);
        }
    }
    if let Some(warning) = warning {
        result["warning"] = json!(warning);
    }
    Ok(result)
}
