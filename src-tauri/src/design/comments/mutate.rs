//! Comment saves and edits: Studio saves, UI edits, Connect pins and agent resolutions.
use crate::checkout::{checkout_token, CHECKOUT_CHANGED};
use crate::design::{
    artboard_name, provenance, COMMENTS, DIR, MAX_COMMENTS, MAX_COMMENTS_FILE, Result,
};
use crate::design::artboards::{artboard_in, resolve_snapshot_name};
use crate::design::canvas::canvas_file_revision;
use crate::design::file_io::{checked_read_metadata, read_stable_bytes};
use crate::design::fs::{design_dir_for_write, sweep_stale_leftovers, DesignDir};
use crate::design::system::system_modified_in;
use crate::design::board_write::restore_after;
use crate::design::transaction::TransactionTarget;
use sha2::Digest;
use std::path::Path;
use super::{
    check, missing_comment, normalized_comment, normalized_comments, Comment, CommentMutation,
    CommentOrigin, ConnectAccess, ReplyAuthor, Status,
};
use super::read::{
    comments_snapshot_from, COMMENTS_BACKUP, COMMENTS_CORRUPT_REFUSAL, COMMENTS_SKIPPED_REFUSAL,
};
use super::restore::{
    desktop_comment, insert_restorable, restored_comment, DeletedComment, RESTORED_BOARD_CHANGED,
};
use super::revision::{check_board_references, check_snapshot_revision, stored_revision};
#[cfg(test)]
use crate::checkout::with_checkout_lock;
#[cfg(test)]
use super::revision::comments_revision;

#[cfg(test)]
pub(crate) fn save_comments(root: &Path, list: &[Comment]) -> Result<()> {
    let revision = comments_revision(root)?;
    with_checkout_lock(root, || {
        save_comments_checked(root, list, Some(revision)).map(drop)
    })
}

/// A Studio save keeps the verified origin and phone access of a stored pin while its
/// text and target stay the same, and its phone status access while the status and target
/// stay the same. New pins and pins with edited text or targets are the desktop's.
/// Phone pins keep their stored timestamp. Notes keep their trust while the note, request
/// text and target stay the same.
/// Retained phone replies keep their stored payload and only keep their phone attribution
/// while the parent and all preceding replies match. Other replies keep their author
/// when unchanged.
fn with_desktop_origin(list: &[Comment], stored: &[Comment]) -> Vec<Comment> {
    list.iter()
        .cloned()
        .map(|mut comment| {
            let Some(old) = stored.iter().find(|old| old.id == comment.id) else {
                return desktop_comment(comment);
            };
            // Compared in the form the save normalized the client's comment to.
            let old = &normalized_comment(old.clone());
            let same_target = old.artboard == comment.artboard
                && old.selector == comment.selector
                && old.bbox == comment.bbox;
            let same_parent = same_target && old.text == comment.text;
            if old.connect_access.is_some() {
                comment.created_at = old.created_at;
            }
            let mut phone_replies = std::collections::HashMap::new();
            let mut other_replies = Vec::new();
            let mut stored_prefix = provenance::discussion_prefix(old);
            for reply in &old.replies {
                if reply.connect_access.is_some() {
                    phone_replies.insert(reply.id.as_str(), (reply, stored_prefix.clone().finalize()));
                } else {
                    other_replies.push(reply);
                }
                provenance::extend_discussion_prefix(&mut stored_prefix, reply);
            }
            let mut prefix = provenance::discussion_prefix(&comment);
            for reply in &mut comment.replies {
                // Keep the original payload too, so an edited reply cannot speak for the phone.
                if let Some((stored, expected_prefix)) = phone_replies.remove(reply.id.as_str()) {
                    *reply = stored.clone();
                    if prefix.clone().finalize() != expected_prefix {
                        reply.connect_access = None;
                        comment.replies_trusted = false;
                    }
                } else {
                    reply.connect_access = None;
                    // A stored reply can vouch for one copy of its payload.
                    if let Some(index) = other_replies.iter().position(|stored| *stored == reply) {
                        other_replies.swap_remove(index);
                    } else {
                        reply.author = ReplyAuthor::User;
                    }
                }
                provenance::extend_discussion_prefix(&mut prefix, reply);
            }
            if same_parent {
                comment.origin = old.origin;
                comment.connect_access = old.connect_access;
            } else {
                comment.origin = Some(CommentOrigin::Desktop);
                comment.connect_access = None;
            }
            comment.status_connect_access = if same_target && old.status == comment.status {
                old.status_connect_access
            } else {
                None
            };
            // Unverified replies stay unverified, whatever the Studio sends back.
            comment.replies_trusted &= old.replies_trusted;
            comment.note_trusted = comment.note.as_ref()
                .map(|_| same_parent && comment.note == old.note && old.note_trusted == Some(true));
            comment
        })
        .collect()
}

/// A full comments save from the Studio. It needs the revision of the stored file
/// (readable or not). Over a structurally unreadable `comments.json` it is the explicit
/// recovery, Reset comments: the damaged file is staged by rename within the pinned
/// directory. The first damaged copy is kept at [`COMMENTS_BACKUP`].
pub(in crate::design) fn save_comments_checked(
    root: &Path,
    list: &[Comment],
    expected_modified: Option<u64>,
) -> Result<Option<String>> {
    let normalized = normalized_comments(list);
    let list = normalized.as_slice();
    let dir = design_dir_for_write(root, true)?.ok_or("Could not create the design folder.")?;
    let stored = comments_snapshot_from(dir.open_file(COMMENTS)?, &dir.checkout_root)?;
    check_snapshot_revision(expected_modified, stored.modified, "Comments")?;
    // A readable array whose read skipped entries: saving the kept list would erase them.
    if !stored.corrupt && stored.warning.is_some() {
        return Err(COMMENTS_SKIPPED_REFUSAL.into());
    }
    let with_origin = with_desktop_origin(list, &stored.comments);
    let list = with_origin.as_slice();
    let text = check_comments(list, &dir.checkout_root)?;
    // Git or an editor can remove a board without updating comments.json. Carry its
    // unchanged comments forward when a save edits comments on another board.
    check_board_references(
        Some(&dir),
        list.iter()
            .filter(|comment| !stored.comments.contains(comment))
            .map(|comment| comment.artboard.as_str()),
    )?;
    let corrupt = stored.corrupt;
    if !corrupt {
        return write_comments_restoring(&dir, text.as_bytes(), None).map(|()| None);
    }
    sweep_stale_leftovers(&dir);
    if dir.stat_file(COMMENTS)?.is_none() {
        let transaction = dir
            .begin_targets_transaction(&[TransactionTarget::replace(COMMENTS, text.as_bytes())])?;
        dir.run_transaction(transaction, || {
            dir.write_atomic_reporting(COMMENTS, text.as_bytes(), None)
                .map_err(String::from)
        })?;
        return Ok(Some(
            "comments.json was unreadable and was replaced.".into(),
        ));
    }
    let earlier_backup = dir.stat_file(COMMENTS_BACKUP)?.is_some();
    let (target, warning) = if earlier_backup {
        (
            TransactionTarget::quarantine_replace(COMMENTS, text.as_bytes()),
            format!(
                "comments.json was unreadable and was replaced; the earlier backup at \
                 {DIR}/{COMMENTS_BACKUP} was kept."
            ),
        )
    } else {
        (
            TransactionTarget::move_to_backup(COMMENTS, text.as_bytes(), COMMENTS_BACKUP),
            format!(
                "comments.json was unreadable; it was moved to {DIR}/{COMMENTS_BACKUP} before \
                 comments were reset."
            ),
        )
    };
    let transaction = dir.begin_targets_transaction(&[target])?;
    dir.run_transaction(transaction, || {
        dir.write_atomic_reporting(COMMENTS, text.as_bytes(), None)
            .map_err(String::from)
    })?;
    Ok(Some(warning))
}

#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
pub(in crate::design) enum CommentMutationResult {
    Deleted(Box<DeletedComment>),
    #[serde(rename_all = "camelCase")]
    Status {
        previous_status: Status,
        status_restore_token: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        status_connect_access: Option<ConnectAccess>,
    },
}

/// Applies a UI edit to current disk state without replacing other comments or agent notes.
#[cfg(test)]
pub(in crate::design) fn mutate_comment(
    root: &Path,
    mutation: CommentMutation,
) -> Result<Option<DeletedComment>> {
    let result = with_checkout_lock(root, || mutate_comment_unlocked(root, mutation))?;
    Ok(match result {
        Some(CommentMutationResult::Deleted(comment)) => Some(*comment),
        _ => None,
    })
}

/// A UI edit over the readable comments. Refused while the read skipped any entry (see
/// [`COMMENTS_SKIPPED_REFUSAL`]), so a rewrite never drops them.
pub(in crate::design) fn mutate_comment_unlocked(
    root: &Path,
    mutation: CommentMutation,
) -> Result<Option<CommentMutationResult>> {
    // Only adding or restoring a pin may create the design folder: a delete or status
    // change with no folder (so no comments) leaves the checkout untouched.
    let creates = matches!(
        mutation,
        CommentMutation::Add { .. } | CommentMutation::Restore { .. }
    );
    let Some(dir) = design_dir_for_write(root, creates)? else {
        return match mutation {
            CommentMutation::SetStatus { id, .. } => Err(missing_comment(&id)),
            _ if creates => Err("Could not create the design folder.".into()),
            _ => Ok(None),
        };
    };
    let pin_revision = match &mutation {
        CommentMutation::Add {
            comment,
            expected_board_modified,
            expected_canvas_modified,
            expected_system_modified,
        } => Some((
            comment.artboard.clone(),
            *expected_board_modified,
            *expected_canvas_modified,
            *expected_system_modified,
        )),
        _ => None,
    };
    let check_pin = || {
        let Some((artboard, board, canvas, system)) = &pin_revision else { return Ok(()) };
        const BOARD_CHANGED: &str =
            "Artboard changed since you placed this pin. Refresh and place it again.";
        const CANVAS_CHANGED: &str =
            "Canvas changed since you placed this pin. Refresh and place it again.";
        const SYSTEM_CHANGED: &str =
            "Design tokens changed since you placed this pin. Refresh and place it again.";
        if let Some(expected) = board {
            let name = artboard_name(artboard)?;
            let board = artboard_in(&dir, &name).map_err(|_| BOARD_CHANGED)?;
            if board.is_none_or(|board| board.modified != *expected) {
                return Err(BOARD_CHANGED.into());
            }
        }
        if let Some(expected) = canvas {
            if canvas_file_revision(Some(&dir)).map_err(|_| CANVAS_CHANGED)? != *expected {
                return Err(CANVAS_CHANGED.into());
            }
        }
        if let Some(expected) = system {
            if system_modified_in(Some(&dir)).map_err(|_| SYSTEM_CHANGED)? != *expected {
                return Err(SYSTEM_CHANGED.into());
            }
        }
        Ok(())
    };
    check_pin()?;
    let before_rename = pin_revision.as_ref().map(|_| &check_pin as &dyn Fn() -> Result<()>);
    update_comments_in(&dir, None, before_rename, |current| {
        Ok(match mutation {
            CommentMutation::Add { comment, .. } => {
                // A new pin from the Studio is the desktop's: any phone access level the
                // client sent is dropped before the save signs it.
                insert_restorable(&dir, current, desktop_comment(comment), None, false)?;
                None
            }
            CommentMutation::Restore {
                comment,
                index,
                restore_token,
                original_artboard,
                expected_board_modified,
            } => {
                if let Some(expected) = expected_board_modified {
                    let name = artboard_name(&comment.comment.artboard)?;
                    let board = artboard_in(&dir, &name).map_err(|_| RESTORED_BOARD_CHANGED)?;
                    if board.is_none_or(|board| board.modified != expected) {
                        return Err(RESTORED_BOARD_CHANGED.into());
                    }
                }
                // An undo of a delete: provenance comes back only with the host's token.
                let token = restore_token.or(comment.restore_token);
                let restored = restored_comment(
                    &dir,
                    comment.comment,
                    token.as_deref(),
                    original_artboard.as_deref(),
                )?;
                insert_restorable(&dir, current, restored, index.or(comment.index), true)?;
                None
            }
            CommentMutation::SetStatus { id, status, status_restore_token } => {
                let found = current
                    .iter_mut()
                    .find(|c| c.id == id)
                    .ok_or_else(|| missing_comment(&id))?;
                let previous_status = found.status;
                let previous_access = found.status_connect_access;
                let access = if let Some(token) = status_restore_token.as_deref() {
                    provenance::verify_status_restore_token(&dir.checkout_root, found, status, token)
                        .ok_or("Comment changed since its status was edited. Refresh before undoing.")?
                } else {
                    None
                };
                found.status = status;
                found.status_connect_access = access;
                Some(CommentMutationResult::Status {
                    previous_status,
                    status_restore_token: provenance::status_restore_token(
                        &dir.checkout_root, found, previous_status, previous_access,
                    ),
                    status_connect_access: access,
                })
            }
            CommentMutation::Delete { id } => current
                .iter()
                .position(|c| c.id == id)
                .map(|index| {
                    let comment = current.remove(index);
                    let board = dir.stat_entry(&comment.artboard).ok().flatten().and_then(|stat| stat.key);
                    CommentMutationResult::Deleted(Box::new(DeletedComment {
                        restore_token: (board.is_some() || comment.connect_access.is_some()).then(|| {
                            provenance::restore_token_for_pin(&dir.checkout_root, &comment, board)
                        }),
                        index: Some(index),
                        comment,
                    }))
                }),
        })
    })
}

/// Refusal for a Studio add whose id is already taken.
pub(crate) const COMMENT_EXISTS: &str =
    "A comment with this id already exists. Refresh and place the pin again.";

/// The checkout lock is held by the caller. Keep the OS lock through the edit and commit.
#[cfg(test)]
pub(crate) fn update_comments_unlocked<T>(
    root: &Path,
    edit: impl FnOnce(&mut Vec<Comment>) -> Result<T>,
) -> Result<T> {
    update_comments_checked_unlocked(root, None, None, edit)
}

pub(crate) fn update_comments_checked_unlocked<T>(
    root: &Path,
    expected_checkout: Option<&str>,
    expected_modified: Option<u64>,
    edit: impl FnOnce(&mut Vec<Comment>) -> Result<T>,
) -> Result<T> {
    if let Some(dir) = design_dir_for_write(root, false)? {
        if expected_checkout.is_some_and(|expected| dir.checkout_token != expected) {
            return Err(CHECKOUT_CHANGED.into());
        }
        return update_comments_in(&dir, expected_modified, None, edit);
    }
    // No design folder, so no comments: run the edit (which can still refuse) on an empty
    // list first, and create the folder only to save a non-empty result.
    if let Some(expected) = expected_checkout {
        if checkout_token(root)? != expected {
            return Err(CHECKOUT_CHANGED.into());
        }
    }
    if expected_modified.is_some_and(|expected| expected != 0) {
        return Err(COMMENTS_CHANGED.into());
    }
    let mut current = Vec::new();
    let result = edit(&mut current)?;
    if current.is_empty() {
        return Ok(result);
    }
    // Validate before creating the folder; the stored form is bound to the checkout below.
    check_comments(&current, root)?;
    let dir = design_dir_for_write(root, true)?.ok_or("Could not create the design folder.")?;
    if expected_checkout.is_some_and(|expected| dir.checkout_token != expected) {
        return Err(CHECKOUT_CHANGED.into());
    }
    // The folder appeared meanwhile: build on what it holds instead.
    let snapshot = comments_snapshot_from(dir.open_file(COMMENTS)?, &dir.checkout_root)?;
    if snapshot.modified != 0 || snapshot.corrupt {
        return Err(COMMENTS_CHANGED.into());
    }
    let text = check_comments(&current, &dir.checkout_root)?;
    write_comments_restoring(&dir, text.as_bytes(), None)?;
    Ok(result)
}

const COMMENTS_CHANGED: &str = "Comments changed since you last read them. Refresh before editing.";

/// Resolve a Connect pin's board spelling using the same directory as the comments.
/// When `.html` is explicitly supplied, require an exact directory entry match (as in `read`).
pub(crate) fn add_comment_unlocked(
    root: &Path,
    requested: &str,
    check_render: impl Fn(&str) -> Result<()>,
    make_comment: impl FnOnce(String) -> Result<Comment>,
) -> Result<Comment> {
    let exact = requested.trim().ends_with(".html");
    let name = artboard_name(requested)?;
    let dir =
        design_dir_for_write(root, false)?.ok_or_else(|| format!("No artboard named {name}."))?;
    let name = resolve_snapshot_name(&dir, requested, exact)?;
    dir.stat_file(&name)?
        .ok_or_else(|| format!("No artboard named {name}."))?;
    let check_render = || check_render(&name);
    check_render()?;
    let comment = normalized_comment(make_comment(name.clone())?);
    update_comments_in(&dir, None, Some(&check_render), |current| {
        current.push(comment.clone());
        Ok(comment)
    })
}

fn update_comments_in<T>(
    dir: &DesignDir,
    expected_modified: Option<u64>,
    before_rename: Option<&dyn Fn() -> Result<()>>,
    edit: impl FnOnce(&mut Vec<Comment>) -> Result<T>,
) -> Result<T> {
    let snapshot = comments_snapshot_from(dir.open_file(COMMENTS)?, &dir.checkout_root)?;
    // A blind mutation cannot build on the empty fallback of a corrupt snapshot.
    if snapshot.corrupt {
        return Err(COMMENTS_CORRUPT_REFUSAL.into());
    }
    // Nor on a salvaged one: a readable array's warning means entries were skipped, and
    // rewriting the file from the kept list would erase them with no backup.
    if snapshot.warning.is_some() {
        return Err(COMMENTS_SKIPPED_REFUSAL.into());
    }
    if expected_modified.is_some_and(|expected| expected != snapshot.modified) {
        return Err(COMMENTS_CHANGED.into());
    }
    let absent = dir.stat_file(COMMENTS)?.is_none();
    let mut current = snapshot.comments;
    let unchanged = current.clone();
    let result = edit(&mut current)?;
    // A no-op edit (a delete of a missing id) never creates an empty comments.json.
    if absent && current == unchanged {
        return Ok(result);
    }
    let text = check_comments(&current, &dir.checkout_root)?;
    write_comments_restoring(dir, text.as_bytes(), before_rename)?;
    Ok(result)
}

fn write_comments_restoring(
    dir: &DesignDir,
    bytes: &[u8],
    before_rename: Option<&dyn Fn() -> Result<()>>,
) -> Result<()> {
    let previous = dir
        .open_file(COMMENTS)?
        .map(|file| {
            let metadata = checked_read_metadata(&file)?;
            let modified = metadata.modified().map_err(|error| error.to_string())?;
            let bytes = read_stable_bytes(&file, COMMENTS, MAX_COMMENTS_FILE, &metadata)?;
            Ok::<_, String>((bytes, modified))
        })
        .transpose()?;
    dir.write_atomic_checked(COMMENTS, bytes, None, before_rename)
        .map_err(|error| {
            if error.published {
                restore_after(dir, COMMENTS, previous.as_ref(), error.message)
            } else {
                error.message
            }
        })
}
/// `list` validated and serialized for `comments.json` in the checkout at `checkout` (its
/// canonical root, [`DesignDir::checkout_root`]), each entry signed for that checkout.
pub(in crate::design) fn check_comments(list: &[Comment], checkout: &Path) -> Result<String> {
    if list.len() > MAX_COMMENTS {
        return Err(format!("At most {MAX_COMMENTS} comments."));
    }
    let mut ids = std::collections::HashSet::with_capacity(list.len());
    for comment in list {
        check(comment)?;
        if !ids.insert(&comment.id) {
            return Err("Duplicate comment ID.".into());
        }
    }
    // Each entry carries a fresh provenance signature: the host only writes comments whose
    // origin and phone access came from a verified read or were set by the host itself.
    let physical_key = provenance::physical_checkout_key(checkout)?;
    let stored = list
        .iter()
        .map(|comment| provenance::stored_value(checkout, &physical_key, comment))
        .collect::<Result<Vec<_>>>()?;
    let text = serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())? + "\n";
    if text.len() as u64 > MAX_COMMENTS_FILE {
        return Err("Comments are too large.".into());
    }
    Ok(text)
}

/// Marks one comment resolved, with an optional note from the agent.
#[cfg(test)]
pub(in crate::design) fn resolve(root: &Path, id: &str, note: Option<String>) -> Result<Comment> {
    with_checkout_lock(root, || resolve_unlocked(root, id, note).map(|(comment, _)| comment))
}
pub(in crate::design) fn resolve_unlocked(
    root: &Path,
    id: &str,
    note: Option<String>,
) -> Result<(Comment, u64)> {
    let dir = design_dir_for_write(root, false)?.ok_or_else(|| missing_comment(id))?;
    let resolved = update_comments_in(&dir, None, None, |current| {
        let found = current
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| missing_comment(id))?;
        let resolved = normalized_comment(Comment {
            status: Status::Resolved,
            note_trusted: if note.is_some() { Some(true) } else { found.note_trusted },
            note: note.or_else(|| found.note.clone()),
            status_connect_access: None,
            ..found.clone()
        });
        *found = resolved.clone();
        Ok(resolved)
    })?;
    let modified = stored_revision(Some(&dir), COMMENTS, MAX_COMMENTS_FILE)?;
    Ok((resolved, modified))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::comments::comments_snapshot;
    use std::{fs, path::PathBuf};

    struct Checkout(PathBuf);

    impl Drop for Checkout {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn checkout_with_board() -> Checkout {
        let checkout = Checkout(std::env::temp_dir().join(format!(
            "pandacode-design-comment-save-{}", uuid::Uuid::new_v4()
        )));
        let design = checkout.0.join(DIR);
        fs::create_dir_all(&design).unwrap();
        fs::write(design.join("live.html"), "<h1>Live</h1>").unwrap();
        checkout
    }

    fn sample_pin() -> Comment {
        serde_json::from_value(serde_json::json!({
            "id":"pin", "artboard":"live.html", "selector":"h1",
            "bbox":{"x":0,"y":0,"width":1,"height":1},
            "text":"Fix the heading", "status":"open", "createdAt":1,
        })).unwrap()
    }

    #[test]
    fn full_save_binds_agent_note_to_its_request_and_target() {
        let checkout = checkout_with_board();
        let root = &checkout.0;
        fs::write(root.join(DIR).join("other.html"), "<h1>Other</h1>").unwrap();
        for change in ["unchanged", "request", "board", "selector", "bounds"] {
            save_comments(root, &[sample_pin()]).unwrap();
            let mut pin = resolve(root, "pin", Some("Fixed the heading.".into())).unwrap();
            match change {
                "request" => pin.text = "Replace the logo".into(),
                "board" => pin.artboard = "other.html".into(),
                "selector" => pin.selector = "header".into(),
                "bounds" => pin.bbox.x = 1.0,
                _ => {}
            }
            save_comments(root, &[pin]).unwrap();
            let saved = comments_snapshot(root).unwrap().comments.remove(0);
            assert_eq!(saved.note.as_deref(), Some("Fixed the heading."));
            assert_eq!(saved.note_trusted, Some(change == "unchanged"), "{change}");
        }
    }

    #[test]
    fn full_save_preserves_the_timestamp_of_an_attributed_phone_pin() {
        let checkout = checkout_with_board();
        let root = &checkout.0;
        let mut pin = with_checkout_lock(root, || {
            add_comment_unlocked(root, "live.html", |_| Ok(()), |artboard| Ok(Comment {
                artboard,
                connect_access: Some(ConnectAccess::Full),
                ..sample_pin()
            }))
        }).unwrap();
        let original_timestamp = pin.created_at;
        pin.created_at += 100;
        save_comments(root, &[pin]).unwrap();
        let saved = comments_snapshot(root).unwrap().comments.remove(0);
        assert_eq!(saved.connect_access, Some(ConnectAccess::Full));
        assert_eq!(saved.created_at, original_timestamp);
    }

    #[test]
    fn guarded_save_carries_an_unchanged_orphan_and_rejects_new_or_changed_orphans() {
        let checkout = Checkout(std::env::temp_dir().join(format!(
            "pandacode-design-comment-orphans-{}", uuid::Uuid::new_v4()
        )));
        let design = checkout.0.join(DIR);
        fs::create_dir_all(&design).unwrap();
        fs::write(design.join("live.html"), "<h1>Live</h1>").unwrap();
        // An external board deletion leaves its pin and its reply in comments.json.
        fs::write(design.join(COMMENTS), r#"[
            {"id":"orphan","artboard":"removed.html","selector":"h1",
             "bbox":{"x":0,"y":0,"width":1,"height":1},
             "text":"  Keep this wording  ","status":"open","createdAt":1,
             "replies":[{"id":"old-reply","author":"user","text":"Existing reply","createdAt":2}]},
            {"id":"live","artboard":"live.html","selector":"h1",
             "bbox":{"x":0,"y":0,"width":1,"height":1},
             "text":"Live pin","status":"open","createdAt":3}
        ]"#).unwrap();

        let save = |comments: &[Comment], revision| {
            with_checkout_lock(&checkout.0, || {
                save_comments_checked(&checkout.0, comments, Some(revision))
            })
        };
        let before = comments_snapshot(&checkout.0).unwrap();
        let mut edited = before.comments.clone();
        edited[1].text = "Edited live pin".into();
        save(&edited, before.modified).unwrap();
        let saved = comments_snapshot(&checkout.0).unwrap();
        edited[1].origin = Some(CommentOrigin::Desktop);
        assert_eq!(saved.comments, edited);
        assert!(save(&edited, before.modified).unwrap_err().contains("Comments conflict"));

        edited[0].text = "Changed orphan".into();
        assert_eq!(save(&edited, saved.modified).unwrap_err(), "Artboard removed.html no longer exists.");
        edited[0].clone_from(&saved.comments[0]);
        let mut added = edited[0].clone();
        added.id = "new-orphan".into();
        edited.push(added);
        assert_eq!(save(&edited, saved.modified).unwrap_err(), "Artboard removed.html no longer exists.");
        assert_eq!(comments_snapshot(&checkout.0).unwrap().comments, saved.comments);
    }
}
