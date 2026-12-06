//! Reading `comments.json` tolerantly: snapshots, and salvage of the valid entries.
use crate::checkout::checkout_token;
use crate::design::read_lock::with_design_read_lock;
use crate::design::{bounded_warning, provenance, COMMENTS, MAX_COMMENTS, MAX_COMMENTS_FILE, Result};
use crate::design::file_io::{checked_read_metadata, read_stable_bytes};
use crate::design::fs::{file_fingerprint, js_revision, open_design_dir_read, DesignDir};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use super::{check, Comment};
use super::revision::metadata_revision;
#[cfg(test)]
use crate::checkout::with_checkout_lock;
use std::fs;

#[cfg(test)]
pub fn comments(root: &Path) -> Result<Vec<Comment>> {
    with_checkout_lock(root, || comments_unlocked(root))
}

/// The readable comments. Never fails on a damaged `comments.json` (see
/// [`comments_snapshot_from`]): readers list what survives, or nothing.
#[cfg(test)]
pub(crate) fn comments_unlocked(root: &Path) -> Result<Vec<Comment>> {
    Ok(comments_snapshot_unlocked(root)?.comments)
}

/// [`comments_snapshot_from`] for a pinned design folder.
pub(in crate::design) fn comments_snapshot_in(dir: &DesignDir) -> Result<CommentsSnapshot> {
    match dir.open_file_with_io_error(COMMENTS)? {
        Ok(file) => comments_snapshot_bound(file, &dir.checkout_root, Some(&dir.recovery_key)),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            let stat = dir.stat_entry(COMMENTS)?.ok_or_else(|| error.to_string())?;
            Ok(corrupt_comments(
                stat.revision(),
                "comments.json could not be read; showing empty comments.".into(),
            ))
        }
        Err(error) => Err(error.to_string()),
    }
}

/// [`comments_snapshot_from`] for `root`, without the checkout token.
pub(crate) fn comments_snapshot_unlocked(root: &Path) -> Result<CommentsSnapshot> {
    let Some(dir) = open_design_dir_read(root)? else {
        return Ok(CommentsSnapshot::default());
    };
    comments_snapshot_in(&dir)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentsSnapshot {
    pub comments: Vec<Comment>,
    /// Parallel source positions, including gaps from invalid or duplicate entries.
    #[serde(skip)]
    source_indices: Vec<usize>,
    pub modified: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_id: Option<String>,
    /// `comments.json` exists but is oversized, not UTF-8, not JSON or not an array:
    /// `comments` is then empty, `modified` is the damaged file's revision, and mutations
    /// fail closed until Reset comments replaces it. Never stored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub corrupt: bool,
    /// A fixed host message about a damaged or partly skipped `comments.json`. Never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl CommentsSnapshot {
    /// Yields each comment with its zero-based position in the stored array.
    pub(crate) fn into_indexed_comments(self) -> impl Iterator<Item = (usize, Comment)> {
        let source_indices = self.source_indices;
        self.comments.into_iter().enumerate().map(move |(index, comment)| {
            (source_indices.get(index).copied().unwrap_or(index), comment)
        })
    }
}

/// Where Reset comments keeps the unreadable `comments.json` it replaces.
pub(in crate::design) const COMMENTS_BACKUP: &str = "comments.json.corrupt";
pub(in crate::design) const COMMENTS_OVERSIZED: &str =
    "comments.json exceeds the 512 KiB limit; showing empty comments.";
const COMMENTS_NOT_UTF8: &str = "comments.json is not UTF-8 text; showing empty comments.";
const COMMENTS_NOT_ARRAY: &str = "comments.json is not a JSON array; showing empty comments.";
pub(in crate::design) const COMMENTS_CORRUPT_REFUSAL: &str =
    "comments.json is unreadable, so comments cannot be changed without losing it. Reset \
     comments in Design Studio (it keeps the unreadable file as \
     .pandacode/design/comments.json.corrupt) or repair the file by hand.";

/// Why a mutation is refused over a readable `comments.json` whose read skipped entries
/// (invalid, duplicate ids, or past [`MAX_COMMENTS`]).
pub(in crate::design) const COMMENTS_SKIPPED_REFUSAL: &str =
    "comments.json holds entries that could not be read (invalid, duplicate or past the first \
     500), and changing comments would erase them. Fix or remove those entries in \
     .pandacode/design/comments.json, then try again.";

pub fn comments_snapshot(root: &Path) -> Result<CommentsSnapshot> {
    with_design_read_lock(root, || {
        let mut snapshot = comments_snapshot_unlocked(root)?;
        snapshot.checkout_id = Some(checkout_token(root)?);
        Ok(snapshot)
    })
}

pub(in crate::design) fn open_snapshot(dir: Option<&DesignDir>, name: &str) -> Result<Option<fs::File>> {
    match dir {
        Some(dir) => dir.open_file(name),
        None => Ok(None),
    }
}

/// Reads `comments.json` tolerantly. Filesystem failures (links, non-regular files, a file
/// changing mid-read) still fail. A file over [`MAX_COMMENTS_FILE`] is never read: its
/// revision comes from its metadata. An oversized, non-UTF-8, unparseable or non-array file
/// reads as empty and `corrupt`. In a valid array each entry is checked on its own: valid
/// comments are kept (up to [`MAX_COMMENTS`]) and invalid ones skipped, so one bad entry
/// never hides the rest. Warnings are fixed host messages that never echo file content.
pub(in crate::design) fn comments_snapshot_from(
    file: Option<fs::File>,
    checkout: &Path,
) -> Result<CommentsSnapshot> {
    let physical_key = provenance::physical_checkout_key(checkout).ok();
    comments_snapshot_bound(file, checkout, physical_key.as_deref())
}

fn comments_snapshot_bound(
    file: Option<fs::File>,
    checkout: &Path,
    physical_key: Option<&str>,
) -> Result<CommentsSnapshot> {
    let Some(file) = file else {
        return Ok(CommentsSnapshot::default());
    };
    let metadata = checked_read_metadata(&file)?;
    if metadata.len() > MAX_COMMENTS_FILE {
        let modified = metadata_revision(&file, &metadata)?;
        return Ok(corrupt_comments(modified, COMMENTS_OVERSIZED.into()));
    }
    let bytes = read_stable_bytes(&file, COMMENTS, MAX_COMMENTS_FILE, &metadata)?;
    let modified = js_revision(file_fingerprint(&bytes, &metadata)?);
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(corrupt_comments(modified, COMMENTS_NOT_UTF8.into()));
    };
    let entries = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(entries)) => entries,
        Ok(_) => return Ok(corrupt_comments(modified, COMMENTS_NOT_ARRAY.into())),
        Err(error) => {
            let warning = format!(
                "comments.json is not valid JSON (line {}, col {}); showing empty comments.",
                error.line(),
                error.column()
            );
            return Ok(corrupt_comments(modified, warning));
        }
    };
    let (comments, warning) = salvage_comments(entries, checkout, physical_key);
    let (source_indices, comments) = comments.into_iter().unzip();
    Ok(CommentsSnapshot {
        comments,
        source_indices,
        modified,
        checkout_id: None,
        corrupt: false,
        warning,
    })
}

fn corrupt_comments(modified: u64, warning: String) -> CommentsSnapshot {
    CommentsSnapshot {
        modified,
        corrupt: true,
        warning: bounded_warning(&[warning]),
        ..CommentsSnapshot::default()
    }
}

/// The valid comments of a parsed array, in order and at most [`MAX_COMMENTS`], with a
/// count warning for what was skipped. Provenance is verified against `checkout`.
fn salvage_comments(
    entries: Vec<Value>,
    checkout: &Path,
    physical_key: Option<&str>,
) -> (Vec<(usize, Comment)>, Option<String>) {
    let mut kept = Vec::new();
    let mut invalid = 0usize;
    let mut beyond = false;
    let mut ids = HashSet::new();
    let mut duplicates = 0usize;
    for (index, mut entry) in entries.into_iter().enumerate() {
        let sig = provenance::stored_sig(&entry);
        if let Some(fields) = entry.as_object_mut() {
            fields.remove(provenance::NOTE_TRUSTED_FIELD);
        }
        match serde_json::from_value::<Comment>(entry) {
            Ok(comment) if check(&comment).is_ok() => {
                // Origin, phone access and replies count only when this install signed
                // them in this checkout.
                let comment = provenance::trusted(checkout, physical_key, sig.as_deref(), comment);
                if !ids.insert(comment.id.clone()) {
                    duplicates += 1;
                } else if kept.len() < MAX_COMMENTS {
                    kept.push((index, comment));
                } else {
                    beyond = true;
                }
            }
            _ => invalid += 1,
        }
    }
    let mut parts = Vec::new();
    if invalid > 0 {
        parts.push(format!(
            "Skipped {invalid} invalid comment(s) in comments.json."
        ));
    }
    if duplicates > 0 {
        parts.push(format!(
            "Skipped {duplicates} duplicate comment ID(s) in comments.json."
        ));
    }
    if beyond {
        parts.push(format!(
            "comments.json has more than {MAX_COMMENTS} comments; showing the first {MAX_COMMENTS}."
        ));
    }
    (kept, bounded_warning(&parts))
}
