//! Which checkout a path's writes belong to, once Git worktrees, submodules and vendored
//! repositories are taken into account: the checkout identity the reservation rules and the busy
//! checks of [`super`](crate::checkout_busy) match activity against.
use crate::path_match::{path_in_folder, resolve_path};
use std::path::{Path, PathBuf};

/// Existing Git paths share the identity of their checkout root. Keep missing paths at their
/// own canonical spelling so a deleted worktree never inherits the parent repository's identity.
pub(crate) fn checkout_identity(path: &Path) -> PathBuf {
    let resolved = resolve_path(path);
    if !resolved.exists() {
        return resolved;
    }
    crate::claude_roots::git_checkout_root(&resolved).map_or(resolved, |root| resolve_path(&root))
}

/// Whether any of `others` can be working in the same checkout as `root`.
pub(crate) fn any_same_checkout(root: &Path, others: &[PathBuf]) -> bool {
    if others.is_empty() {
        return false;
    }
    let root_id = checkout_identity(root);
    others
        .iter()
        .any(|other| path_in_checkout_identity(other, &root_id))
}

/// Matches activity against a precomputed checkout identity. An enclosing Git checkout can
/// write to its submodules and vendored repositories. Independent linked worktrees stay separate.
pub(crate) fn path_in_checkout_identity(other: &Path, root_id: &Path) -> bool {
    if path_in_folder(other, root_id, root_id) {
        return !in_nested_checkout(other, root_id);
    }
    let other_resolved = resolve_path(other);
    if !other_resolved.exists() {
        return false;
    }
    let Some(other_root) = crate::claude_roots::git_checkout_root(&other_resolved) else {
        return false;
    };
    let other_id = resolve_path(&other_root);
    path_in_folder(root_id, &other_id, &other_id) && !in_nested_checkout(root_id, &other_id)
}

pub(super) fn checkout_overlaps(a: &Path, b: &Path) -> bool {
    let a_id = checkout_identity(a);
    let b_id = checkout_identity(b);
    path_in_checkout_identity(&b_id, &a_id) || path_in_checkout_identity(&a_id, &b_id)
}

pub(super) fn folder_overlaps(a: &Path, b: &Path) -> bool {
    path_in_folder(b, a, &resolve_path(a)) || path_in_folder(a, b, &resolve_path(b))
}

/// Whether `other` (inside `root`) belongs to a linked worktree strictly below `root`'s own
/// checkout. Only when `root` is itself in a checkout: a plain folder still counts every
/// repository inside it. Submodules and vendored `.git` folders are part of `root`'s working tree
/// (their writes touch it), so keep walking past them to find any enclosing linked worktree.
/// `other` is resolved first: the checkout walk
/// is lexical, so `root/.claude/worktrees/x/..` would otherwise pass through `x` and be taken
/// for that worktree although it names a folder of `root`'s own checkout.
fn in_nested_checkout(other: &Path, root_id: &Path) -> bool {
    if root_id.join(".git").symlink_metadata().is_err() {
        return false;
    }
    let other_resolved = resolve_path(other);
    other_resolved
        .ancestors()
        .take_while(|&ancestor| ancestor != root_id && ancestor.starts_with(root_id))
        .any(crate::claude_roots::is_linked_worktree_root)
}
