//! Whether a checkout-relative path reaches `.pandacode/design` or the root `DESIGN.md`.
//! `git.discard` asks before it deletes
//! or restores anything: a path such as `PANDAC~1/design/comments.json` (a Windows 8.3
//! alias), `.pandacode./design/…` (Win32 drops trailing dots and spaces) or a case variant
//! names the same folder as `.pandacode/design/…`, so each parent is opened relative to the
//! pinned checkout handle, without following links, and compared with the folder itself.
use crate::checkout::{in_checkout, CheckoutDir};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use super::{Result, DESIGN_DOC_FILE};
#[cfg(windows)]
use crate::checkout::WindowsDir;
use std::ffi::OsStr;
use std::path::Component;

#[cfg(unix)]
type DirHandle = std::os::fd::OwnedFd;
#[cfg(windows)]
type DirHandle = std::fs::File;

#[cfg(unix)]
type DirId = (u64, u64);
#[cfg(windows)]
type DirId = (u32, u32, u32);

/// The two components of [`DIR`].
const PANDACODE: &str = ".pandacode";
const DESIGN: &str = "design";

/// Whether `relative` names `.pandacode/design`, one of its entries, or `DESIGN.md`, by
/// spelling or by identity. Anything it cannot verify counts as protected, so
/// the caller runs the Design authorization rather than skipping it.
#[cfg(any(unix, windows))]
pub(crate) fn names_design_entry(checkout: &CheckoutDir, relative: &Path) -> bool {
    let Some(names) = normal_components(relative) else {
        return true;
    };
    spelled_design_entry(&names) || design_entry_by_identity(checkout, &names).unwrap_or(true)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn names_design_entry(_checkout: &CheckoutDir, relative: &Path) -> bool {
    normal_components(relative).is_none_or(|names| spelled_design_entry(&names))
}

/// Whether any of `paths` (relative to the checkout at `root`) reaches a Design entry
/// ([`names_design_entry`]), checked through one no-follow open of the checkout.
pub(crate) fn any_design_entry<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a String>,
) -> Result<bool> {
    in_checkout(root, |checkout| {
        Ok(paths
            .into_iter()
            .any(|path| names_design_entry(checkout, Path::new(path))))
    })
}

impl CheckoutDir {
    /// Find the roots of nested Design checkouts reached by the Git paths. The folder that
    /// contains `.pandacode/design` or `DESIGN.md` owns those Design files, even when a
    /// different repository's index tracks them. Retain every owner when one Design
    /// checkout contains another.
    pub(crate) fn nested_design_roots<'a>(
        &self,
        root: &Path,
        paths: impl IntoIterator<Item = &'a String>,
    ) -> Result<BTreeSet<PathBuf>> {
        let mut roots = BTreeSet::new();
        for path in paths {
            let names = normal_components(Path::new(path)).ok_or("Invalid project path")?;
            if names.len() < 2 {
                continue;
            }
            let mut owner = root.to_owned();
            #[cfg(any(unix, windows))]
            let mut dir = Some(root_handle(self).map_err(|error| error.to_string())?);
            for index in 1..names.len() {
                owner.push(names[index - 1]);
                #[cfg(any(unix, windows))]
                {
                    dir = match dir {
                        Some(parent) => child_dir(&parent, names[index - 1])
                            .map_err(|error| error.to_string())?,
                        None => None,
                    };
                }
                let is_design = spelled_design_entry(&names[index..]);
                #[cfg(any(unix, windows))]
                let is_design = is_design || match &dir {
                    Some(dir) => design_entry_in(dir, &names[index..])
                        .map_err(|error| error.to_string())?,
                    None => false,
                };
                if is_design {
                    roots.insert(owner.clone());
                }
            }
        }
        Ok(roots)
    }
}

/// The normal components of `relative` (`.` skipped); `None` for a root, prefix or `..`.
fn normal_components(relative: &Path) -> Option<Vec<&OsStr>> {
    relative
        .components()
        .filter(|part| *part != Component::CurDir)
        .map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// Whether the path component `name` spells `wanted` as the file system would resolve it:
/// case-insensitively on Windows and macOS, and on Windows without trailing dots and
/// spaces, which Win32 path parsing (and so Git for Windows) drops.
fn component_is(name: &OsStr, wanted: &str) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    #[cfg(windows)]
    let name = name.trim_end_matches(['.', ' ']);
    if cfg!(any(windows, target_os = "macos")) {
        name.eq_ignore_ascii_case(wanted)
    } else {
        name == wanted
    }
}

/// The spelling check also covers an entry a restore from HEAD would create.
fn spelled_design_entry(names: &[&OsStr]) -> bool {
    matches!(names, [first, second, ..] if component_is(first, PANDACODE) && component_is(second, DESIGN))
        || matches!(names, [first] if component_is(first, DESIGN_DOC_FILE))
}

/// Maximum directory nesting scanned under `.pandacode/design` when checking a hard-linked leaf.
#[cfg(any(unix, windows))]
const MAX_DESIGN_WALK_DEPTH: usize = 8;
/// Maximum total entries inspected under `.pandacode/design` for one hard-linked leaf check.
#[cfg(any(unix, windows))]
const MAX_DESIGN_WALK_ENTRIES: usize = 4096;

#[cfg(any(unix, windows))]
struct EntryInfo {
    id: DirId,
    nlink: u64,
    is_symlink: bool,
    is_dir: bool,
}

/// Whether `name` at checkout root names the `.pandacode` directory by spelling or directory
/// identity (used by `manage_workspace_entry` so deleting/renaming an alias of `.pandacode`
/// cannot remove `.pandacode/design` without Design authorization). Fails closed on errors.
#[cfg(any(unix, windows))]
pub(crate) fn names_pandacode_dir(checkout: &CheckoutDir, name: &OsStr) -> bool {
    if component_is(name, PANDACODE) {
        return true;
    }
    let check = || -> std::io::Result<bool> {
        let root = root_handle(checkout)?;
        let Some(pandacode) = child_dir(&root, OsStr::new(PANDACODE))? else {
            return Ok(false);
        };
        let Some(candidate) = child_dir(&root, name)? else {
            return Ok(false);
        };
        Ok(dir_id(&candidate)? == dir_id(&pandacode)?)
    };
    check().unwrap_or(true)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn names_pandacode_dir(_checkout: &CheckoutDir, name: &OsStr) -> bool {
    component_is(name, PANDACODE)
}

/// The identity check: walks the parents of `names` from the pinned checkout handle and
/// reports whether one of them is the design folder, or is `.pandacode` with a next
/// component spelled `design` (a folder a restore would create), or the leaf matches
/// checkout-root `DESIGN.md` or (when hard-linked, `nlink > 1`) any entry inside
/// `.pandacode/design`. A missing parent or leaf ends the walk; any other failure is an error.
#[cfg(any(unix, windows))]
pub(super) fn design_entry_by_identity(
    checkout: &CheckoutDir,
    names: &[&OsStr],
) -> std::io::Result<bool> {
    design_entry_in(&root_handle(checkout)?, names)
}

#[cfg(any(unix, windows))]
fn design_entry_in(root: &DirHandle, names: &[&OsStr]) -> std::io::Result<bool> {
    if names.is_empty() {
        return Ok(false);
    }
    let pandacode_dir = child_dir(root, OsStr::new(PANDACODE))?;
    let (pandacode_id, design_dir, design_id) = match pandacode_dir {
        Some(pandacode) => {
            let pandacode_id = dir_id(&pandacode)?;
            let design_dir = child_dir(&pandacode, OsStr::new(DESIGN))?;
            let design_id = design_dir.as_ref().map(dir_id).transpose()?;
            (Some(pandacode_id), design_dir, design_id)
        }
        None => (None, None, None),
    };

    let mut dir = None;
    for (index, name) in names.iter().enumerate() {
        let parent = dir.as_ref().unwrap_or(root);
        if pandacode_id.is_some() || design_id.is_some() {
            let id = dir_id(parent)?;
            if design_id == Some(id) || (pandacode_id == Some(id) && component_is(name, DESIGN)) {
                return Ok(true);
            }
        }
        if index + 1 == names.len() {
            break;
        }
        match child_dir(parent, name)? {
            Some(child) => dir = Some(child),
            None => return Ok(false),
        }
    }

    let leaf_parent = dir.as_ref().unwrap_or(root);
    let leaf_name = names[names.len() - 1];
    if dir.is_none() && component_is(leaf_name, DESIGN_DOC_FILE) {
        return Ok(true);
    }
    let Some(leaf) = entry_info(leaf_parent, leaf_name)? else {
        return Ok(false);
    };
    if leaf.is_symlink {
        return Err(std::io::Error::other(crate::checkout::NOT_REGULAR));
    }
    if let Some(document) = entry_info(root, OsStr::new(DESIGN_DOC_FILE))? {
        if !document.is_symlink && leaf.id == document.id {
            return Ok(true);
        }
    }
    if leaf.nlink > 1 && !leaf.is_dir {
        if let Some(design_dir) = design_dir.as_ref() {
            let mut remaining = MAX_DESIGN_WALK_ENTRIES;
            if dir_contains_file_id(design_dir, leaf.id, 0, &mut remaining)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(any(unix, windows))]
fn dir_contains_file_id(
    dir: &DirHandle,
    target: DirId,
    depth: usize,
    remaining_entries: &mut usize,
) -> std::io::Result<bool> {
    if depth > MAX_DESIGN_WALK_DEPTH {
        return Err(std::io::Error::other("design directory exceeds walk depth"));
    }
    for name in list_dir_names(dir, remaining_entries)? {
        let Some(info) = entry_info(dir, &name)? else {
            continue;
        };
        if info.is_symlink {
            continue;
        }
        if info.id == target {
            return Ok(true);
        }
        if info.is_dir {
            if let Some(child) = child_dir(dir, &name)? {
                if dir_contains_file_id(&child, target, depth + 1, remaining_entries)? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn list_dir_names(
    dir: &DirHandle,
    remaining_entries: &mut usize,
) -> std::io::Result<Vec<std::ffi::OsString>> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStringExt};

    let raw = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let stream = unsafe { libc::fdopendir(raw) };
    if stream.is_null() {
        unsafe { libc::close(raw) };
        return Err(std::io::Error::last_os_error());
    }
    struct DirStream(*mut libc::DIR);
    impl Drop for DirStream {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let stream = DirStream(stream);
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            break;
        }
        let bytes = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        if *remaining_entries == 0 {
            return Err(std::io::Error::other("design directory exceeds scan limit"));
        }
        *remaining_entries -= 1;
        names.push(std::ffi::OsString::from_vec(bytes.to_vec()));
    }
    Ok(names)
}

#[cfg(windows)]
fn list_dir_names(
    dir: &DirHandle,
    remaining_entries: &mut usize,
) -> std::io::Result<Vec<std::ffi::OsString>> {
    let path = WindowsDir::final_path(dir).map_err(std::io::Error::other)?;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&path)? {
        let entry = entry?;
        if *remaining_entries == 0 {
            return Err(std::io::Error::other("design directory exceeds scan limit"));
        }
        *remaining_entries -= 1;
        names.push(entry.file_name());
    }
    Ok(names)
}

#[cfg(unix)]
fn entry_info(dir: &DirHandle, name: &OsStr) -> std::io::Result<Option<EntryInfo>> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};

    let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    let id = (stat.st_dev as u64, stat.st_ino as u64);
    #[allow(clippy::unnecessary_cast)]
    let nlink = stat.st_nlink as u64;
    let mode = stat.st_mode & libc::S_IFMT;
    Ok(Some(EntryInfo {
        id,
        nlink,
        is_symlink: mode == libc::S_IFLNK,
        is_dir: mode == libc::S_IFDIR,
    }))
}

#[cfg(windows)]
fn entry_info(dir: &DirHandle, name: &OsStr) -> std::io::Result<Option<EntryInfo>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    let parent = WindowsDir::final_path(dir).map_err(std::io::Error::other)?;
    let file = match std::fs::OpenOptions::new()
        .access_mode(0x0080) // FILE_READ_ATTRIBUTES
        .custom_flags(0x0200_0000 | 0x0020_0000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
        .open(parent.join(name))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let path = WindowsDir::final_path(&file).map_err(std::io::Error::other)?;
    if path.parent() != Some(parent.as_path()) {
        return Err(std::io::Error::other(crate::checkout::NOT_REGULAR));
    }
    let info = crate::checkout::windows_file_info(&file).map_err(std::io::Error::other)?;
    Ok(Some(EntryInfo {
        id: (info.volume, info.index_high, info.index_low),
        nlink: u64::from(info.links),
        is_symlink: info.attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
        is_dir: info.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
    }))
}

#[cfg(unix)]
fn root_handle(checkout: &CheckoutDir) -> std::io::Result<DirHandle> {
    checkout.fd.try_clone()
}

#[cfg(windows)]
fn root_handle(checkout: &CheckoutDir) -> std::io::Result<DirHandle> {
    checkout.pin.file.try_clone()
}

/// The child directory `name` of `parent`, opened without following a link; `None` when
/// nothing or a non-directory is there. A symbolic link is an error.
#[cfg(unix)]
fn child_dir(parent: &DirHandle, name: &OsStr) -> std::io::Result<Option<DirHandle>> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let name = std::ffi::CString::new(name.as_bytes()).map_err(std::io::Error::other)?;
    let error = match crate::tool_images::open_directory_at(
        parent.as_raw_fd(),
        &name,
        crate::tool_images::mount_policy(),
    ) {
        Ok(child) => return Ok(Some(child)),
        Err(error) => error,
    };
    match error.raw_os_error() {
        Some(libc::ENOENT) => Ok(None),
        // Some systems report a no-follow open of a link as ENOTDIR: only a plain file
        // there means "no directory".
        Some(libc::ENOTDIR) => {
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            let found = unsafe {
                libc::fstatat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    &mut stat,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if found != 0 || stat.st_mode & libc::S_IFMT == libc::S_IFLNK {
                return Err(error);
            }
            Ok(None)
        }
        _ => Err(error),
    }
}

#[cfg(windows)]
fn child_dir(parent: &DirHandle, name: &OsStr) -> std::io::Result<Option<DirHandle>> {
    crate::checkout::open_relative_dir_if_present(parent, name)
}

#[cfg(unix)]
fn dir_id(dir: &DirHandle) -> std::io::Result<DirId> {
    use std::os::unix::fs::MetadataExt;
    let stat = std::fs::File::from(dir.try_clone()?).metadata()?;
    Ok((stat.dev(), stat.ino()))
}

#[cfg(windows)]
fn dir_id(dir: &DirHandle) -> std::io::Result<DirId> {
    WindowsDir::file_identity(dir).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_root_design_doc_is_protected_by_spelling_and_identity() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        assert!(any_design_entry(&root, &["DESIGN.md".into()]).unwrap());
        assert!(any_design_entry(&root, &["./DESIGN.md".into()]).unwrap());
        assert!(!any_design_entry(&root, &["docs/DESIGN.md".into()]).unwrap());
        #[cfg(any(windows, target_os = "macos"))]
        assert!(any_design_entry(&root, &["dEsIgN.Md".into()]).unwrap());
        #[cfg(windows)]
        assert!(any_design_entry(&root, &["design.md. ".into()]).unwrap());
        #[cfg(any(unix, windows))]
        {
            std::fs::write(root.join(DESIGN_DOC_FILE), "Design").unwrap();
            std::fs::hard_link(root.join(DESIGN_DOC_FILE), root.join("alias.md")).unwrap();
            std::fs::write(root.join("unrelated.md"), "Design").unwrap();
            assert!(any_design_entry(&root, &["alias.md".into()]).unwrap());
            assert!(!any_design_entry(&root, &["unrelated.md".into()]).unwrap());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nested_design_roots_detects_nested_design_doc_by_spelling_identity_and_depth() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(dir.join("nested/.pandacode/design")).unwrap();
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        let root = dir.canonicalize().unwrap();
        let nested = root.join("nested");
        let deep = root.join("a/b");
        let roots_for = |paths: &[&str]| -> BTreeSet<PathBuf> {
            let owned: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
            in_checkout(&root, |checkout| checkout.nested_design_roots(&root, &owned)).unwrap()
        };

        assert_eq!(roots_for(&["DESIGN.md"]), BTreeSet::new());
        assert_eq!(roots_for(&["nested/README.md"]), BTreeSet::new());
        assert_eq!(roots_for(&["a/b/README.md"]), BTreeSet::new());
        assert_eq!(roots_for(&["nested/.pandacode"]), BTreeSet::new());

        assert_eq!(roots_for(&["nested/DESIGN.md"]), BTreeSet::from([nested.clone()]));
        assert_eq!(roots_for(&["./nested/DESIGN.md"]), BTreeSet::from([nested.clone()]));
        assert_eq!(roots_for(&["nested/./DESIGN.md"]), BTreeSet::from([nested.clone()]));
        assert_eq!(roots_for(&["a/b/DESIGN.md"]), BTreeSet::from([deep.clone()]));
        assert_eq!(
            roots_for(&["nested/.pandacode/design/home.html"]),
            BTreeSet::from([nested.clone()])
        );
        assert_eq!(
            roots_for(&["nested/.pandacode/design/DESIGN.md"]),
            BTreeSet::from([nested.clone(), nested.join(".pandacode/design")])
        );

        #[cfg(any(windows, target_os = "macos"))]
        {
            assert_eq!(roots_for(&["nested/dEsIgN.Md"]), BTreeSet::from([nested.clone()]));
            assert_eq!(roots_for(&["a/b/design.md"]), BTreeSet::from([deep.clone()]));
        }
        #[cfg(windows)]
        assert_eq!(roots_for(&["nested/design.md. "]), BTreeSet::from([nested.clone()]));

        #[cfg(any(unix, windows))]
        {
            std::fs::write(nested.join(DESIGN_DOC_FILE), "# Nested Design\n").unwrap();
            std::fs::hard_link(nested.join(DESIGN_DOC_FILE), nested.join("alias.md")).unwrap();
            std::fs::write(nested.join("unrelated.md"), "# Other\n").unwrap();
            std::fs::write(deep.join(DESIGN_DOC_FILE), "# Deep Design\n").unwrap();
            std::fs::hard_link(deep.join(DESIGN_DOC_FILE), deep.join("alias.md")).unwrap();
            std::fs::write(deep.join("unrelated.md"), "# Other\n").unwrap();

            assert_eq!(roots_for(&["nested/alias.md"]), BTreeSet::from([nested.clone()]));
            assert_eq!(roots_for(&["a/b/alias.md"]), BTreeSet::from([deep.clone()]));
            assert_eq!(roots_for(&["nested/unrelated.md"]), BTreeSet::new());
            assert_eq!(roots_for(&["a/b/unrelated.md"]), BTreeSet::new());
        }

        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn nested_design_roots_fails_closed_on_symlink_intermediate_components() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(dir.join("real_nested")).unwrap();
        std::fs::create_dir_all(dir.join("a/real_b")).unwrap();
        let root = dir.canonicalize().unwrap();
        std::fs::write(root.join("real_nested/DESIGN.md"), "# Design\n").unwrap();
        std::fs::write(root.join("a/real_b/DESIGN.md"), "# Design\n").unwrap();
        std::os::unix::fs::symlink(root.join("real_nested"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("a/real_b"), root.join("a/link")).unwrap();

        for path in ["link/DESIGN.md", "a/link/DESIGN.md", "link/README.md"] {
            let paths = vec![path.to_owned()];
            let result = in_checkout(&root, |checkout| checkout.nested_design_roots(&root, &paths));
            assert!(result.is_err(), "{path} must fail closed across symlink intermediate component");
        }

        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn hard_links_to_root_design_doc_and_design_dir_entries_are_protected() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(dir.join("sub/deep")).unwrap();
        let root = dir.canonicalize().unwrap();

        // 1. Subdirectory hard links to checkout-root DESIGN.md even when `.pandacode/` does not exist.
        std::fs::write(root.join(DESIGN_DOC_FILE), "# Design\n").unwrap();
        std::fs::hard_link(root.join(DESIGN_DOC_FILE), root.join("sub/alias.md")).unwrap();
        std::fs::hard_link(root.join(DESIGN_DOC_FILE), root.join("sub/deep/alias.md")).unwrap();
        std::fs::write(root.join("plain.txt"), "plain").unwrap();
        std::fs::write(root.join("sub/plain.md"), "plain").unwrap();
        std::fs::write(root.join("other_a.txt"), "other").unwrap();
        std::fs::hard_link(root.join("other_a.txt"), root.join("sub/other_b.txt")).unwrap();

        assert!(any_design_entry(&root, &["sub/alias.md".into()]).unwrap());
        assert!(any_design_entry(&root, &["sub/deep/alias.md".into()]).unwrap());
        assert!(!any_design_entry(&root, &["plain.txt".into()]).unwrap());
        assert!(!any_design_entry(&root, &["sub/plain.md".into()]).unwrap());
        assert!(!any_design_entry(&root, &["other_a.txt".into()]).unwrap());
        assert!(!any_design_entry(&root, &["sub/other_b.txt".into()]).unwrap());

        // 2. With `.pandacode/design/` present: external hard links to `.pandacode/design/*`
        //    (at root and in subdirectories) are detected alongside DESIGN.md hard links.
        std::fs::create_dir_all(root.join(".pandacode/design/nested")).unwrap();
        std::fs::write(root.join(".pandacode/design/tokens.json"), "{}").unwrap();
        std::fs::write(root.join(".pandacode/design/home.html"), "<main>Home</main>").unwrap();
        std::fs::write(
            root.join(".pandacode/design/nested/extra.html"),
            "<main>Extra</main>",
        )
        .unwrap();
        std::fs::hard_link(
            root.join(".pandacode/design/tokens.json"),
            root.join("alias.json"),
        )
        .unwrap();
        std::fs::hard_link(
            root.join(".pandacode/design/home.html"),
            root.join("sub/alias.html"),
        )
        .unwrap();
        std::fs::hard_link(
            root.join(".pandacode/design/nested/extra.html"),
            root.join("sub/deep/extra_alias.html"),
        )
        .unwrap();

        assert!(any_design_entry(&root, &["sub/alias.md".into()]).unwrap());
        assert!(any_design_entry(&root, &["sub/deep/alias.md".into()]).unwrap());
        assert!(any_design_entry(&root, &["alias.json".into()]).unwrap());
        assert!(any_design_entry(&root, &["sub/alias.html".into()]).unwrap());
        assert!(any_design_entry(&root, &["sub/deep/extra_alias.html".into()]).unwrap());

        // Normal unrelated files (both nlink == 1 and nlink > 1) still return Ok(false).
        assert!(!any_design_entry(&root, &["plain.txt".into()]).unwrap());
        assert!(!any_design_entry(&root, &["sub/plain.md".into()]).unwrap());
        assert!(!any_design_entry(&root, &["other_a.txt".into()]).unwrap());
        assert!(!any_design_entry(&root, &["sub/other_b.txt".into()]).unwrap());

        std::fs::remove_dir_all(root).unwrap();
    }
}
