//! Revisions of design files a comment save or pin depends on, and their checks.
use crate::checkout::FileKey;
use crate::design::{artboard_name, Result};
use crate::design::file_io::{checked_read_metadata, read_fingerprinted};
use crate::design::fs::{file_fingerprint, js_revision, DesignDir};
use super::read::open_snapshot;
#[cfg(test)]
use crate::checkout::{in_checkout, with_checkout_lock, CheckoutDir};
#[cfg(test)]
use crate::design::{COMMENTS, MAX_COMMENTS_FILE};
#[cfg(test)]
use crate::design::system::MAX_SYSTEM;
#[cfg(test)]
use std::path::Path;
use std::fs;

#[cfg(test)]
pub(in crate::design) fn snapshot_revision(dir: Option<&DesignDir>, name: &str, limit: u64) -> Result<u64> {
    let Some(file) = open_snapshot(dir, name)? else {
        return Ok(0);
    };
    let (_, fingerprint) = read_fingerprinted(file, name, limit)?;
    Ok(js_revision(fingerprint))
}

/// The revision of a file that may be too large to read. Up to `limit` it hashes the bytes
/// like every other design file; a larger file is never loaded, so its revision is derived
/// from its pinned identity, length and timestamps ([`metadata_revision`]).
pub(in crate::design) fn stored_revision(dir: Option<&DesignDir>, name: &str, limit: u64) -> Result<u64> {
    let Some(file) = open_snapshot(dir, name)? else {
        return Ok(0);
    };
    let metadata = checked_read_metadata(&file)?;
    if metadata.len() > limit {
        return metadata_revision(&file, &metadata);
    }
    let (_, fingerprint) = read_fingerprinted(file, name, limit)?;
    Ok(js_revision(fingerprint))
}

/// A revision from an opened file's checked metadata alone, for files never read.
pub(in crate::design) fn metadata_revision(file: &fs::File, metadata: &fs::Metadata) -> Result<u64> {
    Ok(match FileKey::of(file, metadata)? {
        Some(key) => key.revision(),
        None => js_revision(file_fingerprint(&[], metadata)?),
    })
}

#[cfg(test)]
pub(in crate::design) fn comments_revision_in(checkout: &CheckoutDir) -> Result<u64> {
    stored_revision(
        DesignDir::open_in(checkout, false)?.as_ref(),
        COMMENTS,
        MAX_COMMENTS_FILE,
    )
}

#[cfg(test)]
pub(in crate::design) fn canvas_revision_in(checkout: &CheckoutDir) -> Result<u64> {
    snapshot_revision(
        DesignDir::open_in(checkout, false)?.as_ref(),
        "canvas.json",
        MAX_SYSTEM,
    )
}

#[cfg(test)]
pub(in crate::design) fn comments_revision(root: &Path) -> Result<u64> {
    with_checkout_lock(root, || in_checkout(root, comments_revision_in))
}

#[cfg(test)]
pub(in crate::design) fn canvas_revision(root: &Path) -> Result<u64> {
    with_checkout_lock(root, || in_checkout(root, canvas_revision_in))
}

pub(in crate::design) fn check_snapshot_revision(
    expected: Option<u64>,
    current: u64,
    subject: &str,
) -> Result<()> {
    if expected != Some(current) {
        if subject == "Canvas" {
            return Err("Canvas changed since you last read it. Reload before replacing.".into());
        }
        return Err(format!("{subject} conflict: a matching snapshot revision is required. Reload before replacing."));
    }
    Ok(())
}

pub(in crate::design) fn check_board_references<'a>(
    dir: Option<&DesignDir>,
    boards: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let mut names: Option<Vec<String>> = None;
    for board in boards {
        let name = artboard_name(board)?;
        let missing = || format!("Artboard {name} no longer exists.");
        let dir = dir.ok_or_else(missing)?;
        let entries = match &names {
            Some(entries) => entries,
            None => names.insert(dir.names()?),
        };
        if !entries.contains(&name) {
            return Err(missing());
        }
        dir.stat_file(&name)?.ok_or_else(missing)?;
    }
    Ok(())
}
