//! Project-scoped create, rename, delete and save for the file explorer.
//!
//! Mutations stay inside the checkout: the relative path may only contain normal
//! components (no `..`, absolute paths or `.git`), and on Unix each step is
//! `openat` with `O_NOFOLLOW`. A symlink cannot redirect a write or a delete
//! outside the project. Deleting a symlink removes that link, not its target, and a
//! directory delete unlinks a nested symlink without following it.

use super::{scoped_path, FILE_LIMIT};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::Mutex,
};
#[cfg(not(unix))]
use std::{
    fs::File,
    io::{Read, Write},
};

static EDITS: Mutex<()> = Mutex::new(());

pub(super) const ESCAPE: &str = "Choose a file or folder inside the project.";
pub(super) const SYMLINK: &str = "Symbolic links cannot be changed in the explorer.";
pub(super) const EXISTS: &str = "A file or folder with that name already exists.";
pub(super) const NAME: &str = "Enter a single file or folder name.";
pub(super) const STALE: &str = "File changed on disk. Copy your edits, then reload before saving.";

pub(super) fn leaf_ok(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0', ':']) {
        return false;
    }
    if name.eq_ignore_ascii_case(".git") {
        return false;
    }
    #[cfg(windows)]
    {
        if name.ends_with([' ', '.']) {
            return false;
        }
        let stem = name.split('.').next().unwrap_or(name);
        const RESERVED: &[&str] = &[
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ];
        if RESERVED.iter().any(|item| stem.eq_ignore_ascii_case(item)) {
            return false;
        }
    }
    true
}

/// Whether `meta` (from `symlink_metadata` or an open-reparse-point handle) represents a
/// symbolic link or, on Windows, any NTFS reparse point (including directory junctions).
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Whether any component of `path` names `.git` (ASCII case-insensitive).
pub(super) fn path_has_git_component(path: &Path) -> bool {
    path.components().any(|part| match part {
        Component::Normal(name) => name.eq_ignore_ascii_case(".git"),
        _ => false,
    })
}

/// Parse a relative project path into validated normal components, treating both `/` and `\`
/// as separators and rejecting `.`, `..`, root/prefix components, `.git` (any case), NUL bytes,
/// and invalid leaves.
pub(super) fn normalized_relative_components(path: &str) -> Result<Vec<String>, String> {
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err(ESCAPE.into());
    }
    let normalized = path.replace('\\', "/");
    let mut parts = Vec::new();
    for part in Path::new(&normalized).components() {
        let Component::Normal(name) = part else {
            return Err(ESCAPE.into());
        };
        let name = name.to_str().ok_or_else(|| ESCAPE.to_owned())?;
        if !leaf_ok(name) {
            return Err(ESCAPE.into());
        }
        parts.push(name.to_owned());
    }
    if parts.is_empty() {
        return Err(ESCAPE.into());
    }
    Ok(parts)
}

/// A relative project path: normal components only, and nothing that names `.git`
/// (any case) or a Windows alternate data stream.
pub(super) fn validate_relative(path: &str) -> Result<(), String> {
    #[cfg(unix)]
    if path.contains('\\') {
        return Err(ESCAPE.into());
    }
    normalized_relative_components(path).map(|_| ())
}

pub(super) fn canonical_root(root: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(root).map_err(|e| e.to_string())
}

/// The file the OS may open: a regular file whose canonical path is inside `root`.
/// Symlinks are followed only to confirm the target stays in the project; the returned
/// path is that canonical file, never the link.
pub fn openable_file(root: &Path, path: &str) -> Result<PathBuf, String> {
    validate_relative(path)?;
    let root = canonical_root(root)?;
    let target = scoped_path(&root, path)?;
    let resolved = fs::canonicalize(&target).map_err(|e| e.to_string())?;
    if !resolved.starts_with(&root) || path_has_git_component(&resolved) {
        return Err("Symlink points outside the project".into());
    }
    let meta = fs::symlink_metadata(&resolved).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err("Choose an existing file.".into());
    }
    Ok(resolved)
}

fn copy_path(root: &Path, path: &str) -> Result<String, String> {
    let root = canonical_root(root)?;
    if path.is_empty() {
        return Ok(root.to_string_lossy().into_owned());
    }
    validate_relative(path)?;
    let target = scoped_path(&root, path)?;
    let resolved = fs::canonicalize(&target).map_err(|e| e.to_string())?;
    if !resolved.starts_with(&root) || path_has_git_component(&resolved) {
        return Err("Symlink points outside the project".into());
    }
    Ok(resolved.to_string_lossy().into_owned())
}

pub fn manage_entry(
    root: &Path,
    action: &str,
    path: &str,
    name: Option<&str>,
) -> Result<String, String> {
    if action == "path" {
        return copy_path(root, path);
    }
    let _guard = EDITS.lock().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        manage_unix(root, action, path, name)
    }
    #[cfg(not(unix))]
    {
        manage_fallback(root, action, path, name)
    }
}

pub fn file_stamp(root: &Path, path: &str) -> Result<String, String> {
    validate_relative(path)?;
    let root = canonical_root(root)?;
    let target = scoped_path(&root, path)?;
    super::refuse_design_doc_symlink(&root, &target)?;
    #[cfg(unix)]
    let file = unix_edit::open_regular_unix(&root, path, "Choose an existing file.")?;
    #[cfg(not(unix))]
    let file = open_regular_fallback(&root, path, "Choose an existing file.")?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Choose an existing file.".into());
    }
    let modified = meta
        .modified()
        .map_err(|e| e.to_string())?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    Ok(format!("{}:{}", meta.len(), modified.as_nanos()))
}

pub fn write_file(root: &Path, path: &str, content: &str, expected: &str) -> Result<(), String> {
    if content.len() > FILE_LIMIT || content.contains('\0') {
        return Err("Text files must be UTF-8 and no larger than 128 KiB.".into());
    }
    let _guard = EDITS.lock().map_err(|e| e.to_string())?;
    validate_relative(path)?;
    let root = canonical_root(root)?;
    let target = scoped_path(&root, path)?;
    super::refuse_design_doc_symlink(&root, &target)?;
    #[cfg(unix)]
    {
        write_unix(&root, path, content, expected)
    }
    #[cfg(not(unix))]
    {
        write_fallback(&root, path, content, expected)
    }
}

#[cfg(unix)]
mod unix_edit {
    use super::{
        canonical_root, leaf_ok, normalized_relative_components, validate_relative, ESCAPE, EXISTS,
        FILE_LIMIT, NAME, STALE, SYMLINK,
    };
    use std::{
        ffi::{CStr, CString, OsStr, OsString},
        fs::{self, File},
        io::{Read, Seek, SeekFrom, Write},
        os::fd::{AsRawFd, FromRawFd},
        os::unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
        path::{Component, Path, PathBuf},
    };

    pub(super) fn manage_unix(
        root: &Path,
        action: &str,
        path: &str,
        name: Option<&str>,
    ) -> Result<String, String> {
        validate_relative(path)?;
        let (parent, leaf) = open_parent(root, path)?;
        let leaf_c = c_name(&leaf)?;
        match action {
            "new-file" => {
                let file = create_file(&parent, &leaf_c)?;
                drop(file);
                Ok(path.into())
            }
            "new-folder" => {
                mkdir(&parent, &leaf_c)?;
                Ok(path.into())
            }
            "rename" => {
                let name = name.ok_or(NAME)?;
                if !leaf_ok(name) {
                    return Err(NAME.into());
                }
                let parent_path = path.rsplit_once('/').map(|(head, _)| head).unwrap_or("");
                let renamed = if parent_path.is_empty() {
                    name.to_string()
                } else {
                    format!("{parent_path}/{name}")
                };
                validate_relative(&renamed)?;
                if renamed == path {
                    return Ok(path.into());
                }
                let dest = c_name(name)?;
                if let Some(error) = exists(&parent, &dest) {
                    return Err(error);
                }
                rename_exclusive(&parent, &leaf_c, &dest)?;
                Ok(renamed)
            }
            "delete" => {
                delete_at(root, &parent, &leaf_c)?;
                Ok(path.into())
            }
            _ => Err("Unknown file operation.".into()),
        }
    }

    pub(super) fn write_unix(root: &Path, path: &str, content: &str, expected: &str) -> Result<(), String> {
        validate_relative(path)?;
        let (parent, leaf) = open_parent(root, path)?;
        let leaf_c = c_name(&leaf)?;
        let mut current = open_file(&parent, &leaf_c)?;
        if read_text(&mut current)? != expected {
            return Err(STALE.into());
        }
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            current.metadata().map_err(|e| e.to_string())?.permissions().mode() & 0o7777
        };
        let temp = format!(".pandacode-save-{}", uuid::Uuid::new_v4());
        let temp_c = c_name(&temp)?;
        let mut file = create_file(&parent, &temp_c)?;
        let result = (|| {
            file.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            current.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            if read_text(&mut current)? != expected {
                return Err(STALE.into());
            }
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            rename_replace(&parent, &temp_c, &leaf_c)
        })();
        if result.is_err() {
            let _ = unlink(&parent, &temp_c, false);
        }
        result
    }

    pub(super) fn open_regular_unix(root: &Path, path: &str, not_regular: &str) -> Result<File, String> {
        validate_relative(path)?;
        let (parent, leaf) = open_parent(root, path)?;
        let leaf_c = c_name(&leaf)?;
        open_file_with_error(&parent, &leaf_c, not_regular)
    }

    /// Opens a checkout-relative file for read-only preview using fd-pinned `openat(..., O_NOFOLLOW)`.
    ///
    /// Root and intermediate directories are walked strictly with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`
    /// so ancestor-directory symlinks are never followed. Leaf symlinks are resolved via fd-pinned
    /// `readlinkat` within `root` (bounded hops, rejecting escapes, `.git`, and checkout-root `DESIGN.md`
    /// by both path and `(dev, ino)` on the pinned root fd), and every open still passes `O_NOFOLLOW`.
    pub(in super::super) fn open_readable_file(root: &Path, initial_parts: Vec<OsString>) -> Result<File, String> {
        open_readable_file_with(root, initial_parts, |_| Ok(()))
    }

    pub(in super::super) fn open_readable_file_with(
        root: &Path,
        initial_parts: Vec<OsString>,
        check_leaf: impl Fn(&OsStr) -> Result<(), String>,
    ) -> Result<File, String> {
        const MAX_SYMLINK_HOPS: usize = 16;
        const NOT_REGULAR: &str = "Only regular text files can be previewed";

        let root = canonical_root(root)?;
        let root_fd = open_directory(&root)?;
        confirm_inside_canonical(&root, &root_fd)?;

        let initial_is_design_doc = is_root_design_doc_parts(&initial_parts);
        let mut current_parts = initial_parts;
        let mut hops = 0usize;

        loop {
            if current_parts.is_empty() {
                return Err(NOT_REGULAR.into());
            }
            if has_git_component(&current_parts) {
                return Err("Path must stay inside the project".into());
            }
            if hops > 0 && is_root_design_doc_parts(&current_parts) {
                return Err(super::super::DESIGN_DOC_SYMLINK.into());
            }

            let dir_count = current_parts.len() - 1;
            let mut parent_dir: Option<File> = None;
            for (idx, part) in current_parts[..dir_count].iter().enumerate() {
                let name = c_bytes(part.as_bytes())?;
                let dir = parent_dir.as_ref().unwrap_or(&root_fd);
                match openat_dir_raw(dir, &name) {
                    Ok(child) => {
                        confirm_inside_canonical(&root, &child)?;
                        parent_dir = Some(child);
                    }
                    Err(error) => {
                        if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
                            && matches!(node_kind(dir, &name), Ok(Node::Symlink))
                        {
                            if let Ok(link_target) = readlink_at(dir, &name) {
                                match resolve_symlink_parts(&root, &current_parts[..idx], &link_target) {
                                    Ok(mut resolved) => {
                                        resolved.extend(current_parts[idx + 1..].iter().cloned());
                                        if is_root_design_doc_parts(&resolved) {
                                            return Err(super::super::DESIGN_DOC_SYMLINK.into());
                                        }
                                        return Err("Symlinked folders cannot be opened.".into());
                                    }
                                    Err(escape_err) => return Err(escape_err),
                                }
                            }
                            return Err("Symlinked folders cannot be opened.".into());
                        }
                        return Err(error.to_string());
                    }
                }
            }

            let leaf = &current_parts[dir_count];
            let leaf_c = c_bytes(leaf.as_bytes())?;
            let parent = parent_dir.as_ref().unwrap_or(&root_fd);
            match node_kind(parent, &leaf_c)? {
                Node::File => {}
                Node::Symlink => {
                    if initial_is_design_doc && hops == 0 {
                        return Err(super::super::DESIGN_DOC_SYMLINK.into());
                    }
                    if hops >= MAX_SYMLINK_HOPS {
                        return Err("Too many levels of symbolic links.".into());
                    }
                    let link_target = readlink_at(parent, &leaf_c).map_err(|e| e.to_string())?;
                    current_parts =
                        resolve_symlink_parts(&root, &current_parts[..dir_count], &link_target)?;
                    hops += 1;
                    continue;
                }
                Node::Directory | Node::Other => return Err(NOT_REGULAR.into()),
            }

            check_leaf(leaf)?;

            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    leaf_c.as_ptr(),
                    libc::O_RDONLY
                        | libc::O_NOFOLLOW
                        | libc::O_NONBLOCK
                        | libc::O_NOCTTY
                        | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ELOOP) {
                    if initial_is_design_doc && hops == 0 {
                        return Err(super::super::DESIGN_DOC_SYMLINK.into());
                    }
                    if hops >= MAX_SYMLINK_HOPS {
                        return Err("Too many levels of symbolic links.".into());
                    }
                    let link_target = readlink_at(parent, &leaf_c).map_err(|e| e.to_string())?;
                    current_parts =
                        resolve_symlink_parts(&root, &current_parts[..dir_count], &link_target)?;
                    hops += 1;
                    continue;
                }
                return Err(error.to_string());
            }

            let file = owned_fd(fd)?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err(NOT_REGULAR.into());
            }
            if hops > 0 && same_as_root_design_doc(&root_fd, meta.dev(), meta.ino()) {
                return Err(super::super::DESIGN_DOC_SYMLINK.into());
            }
            return Ok(file);
        }
    }

    fn c_name(name: &str) -> Result<CString, String> {
        c_bytes(name.as_bytes())
    }

    fn c_bytes(bytes: &[u8]) -> Result<CString, String> {
        CString::new(bytes).map_err(|_| ESCAPE.into())
    }

    fn open_directory(path: &Path) -> Result<File, String> {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(io_message)
    }

    fn open_parent(root: &Path, path: &str) -> Result<(File, String), String> {
        let root = canonical_root(root)?;
        let mut dir = open_directory(&root)?;
        confirm_inside_canonical(&root, &dir)?;
        let mut parts = normalized_relative_components(path)?;
        let leaf = parts.pop().ok_or(ESCAPE)?;
        for part in parts {
            let name = c_name(&part)?;
            dir = openat_dir(&dir, &name)?;
            confirm_inside_canonical(&root, &dir)?;
        }
        Ok((dir, leaf))
    }

    fn openat_dir_raw(dir: &File, name: &CStr) -> std::io::Result<File> {
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: fd is a fresh descriptor from openat, and File closes it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn openat_dir(dir: &File, name: &CStr) -> Result<File, String> {
        openat_dir_raw(dir, name).map_err(|error| {
            // Linux returns ENOTDIR, not ELOOP, for O_DIRECTORY|O_NOFOLLOW on a symlink.
            if error.raw_os_error() == Some(libc::ENOTDIR)
                && matches!(node_kind(dir, name), Ok(Node::Symlink))
            {
                return SYMLINK.into();
            }
            io_message(error)
        })
    }

    fn open_file(dir: &File, name: &CStr) -> Result<File, String> {
        open_file_with_error(dir, name, "Only regular text files can be edited.")
    }

    fn open_file_with_error(dir: &File, name: &CStr, not_regular: &str) -> Result<File, String> {
        match node_kind(dir, name)? {
            Node::File => {}
            Node::Symlink => return Err(SYMLINK.into()),
            Node::Directory | Node::Other => return Err(not_regular.into()),
        }
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_NOCTTY
                    | libc::O_CLOEXEC,
            )
        };
        let file = owned_fd(fd)?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err(not_regular.into());
        }
        Ok(file)
    }

    fn has_git_component(parts: &[OsString]) -> bool {
        parts
            .iter()
            .any(|part| part.to_str().is_some_and(|name| name.eq_ignore_ascii_case(".git")))
    }

    fn is_root_design_doc_parts(parts: &[OsString]) -> bool {
        parts.len() == 1
            && parts[0]
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(crate::design::DESIGN_DOC_FILE))
    }

    fn same_as_root_design_doc(root_fd: &File, dev: u64, ino: u64) -> bool {
        let Ok(name) = CString::new(crate::design::DESIGN_DOC_FILE.as_bytes()) else {
            return false;
        };
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        let rc = unsafe {
            libc::fstatat(
                root_fd.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            return false;
        }
        #[allow(clippy::unnecessary_cast)]
        {
            stat.st_dev as u64 == dev && stat.st_ino as u64 == ino
        }
    }

    fn readlink_at(dir: &File, name: &CStr) -> std::io::Result<PathBuf> {
        let mut size = 256usize;
        loop {
            let mut buf = vec![0u8; size];
            let n = unsafe {
                libc::readlinkat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    buf.as_mut_ptr().cast::<libc::c_char>(),
                    buf.len(),
                )
            };
            if n < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let n = n as usize;
            if n < buf.len() {
                return Ok(PathBuf::from(OsStr::from_bytes(&buf[..n])));
            }
            if size >= 64 * 1024 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Symlink target is too long.",
                ));
            }
            size *= 2;
        }
    }

    fn resolve_symlink_parts(
        root: &Path,
        parent_parts: &[OsString],
        target: &Path,
    ) -> Result<Vec<OsString>, String> {
        if target.is_absolute() {
            let mut abs = Vec::new();
            for component in target.components() {
                match component {
                    Component::RootDir => abs.clear(),
                    Component::CurDir => {}
                    Component::ParentDir => {
                        abs.pop();
                    }
                    Component::Normal(part) => abs.push(part.to_os_string()),
                    Component::Prefix(_) => return Err("Symlink points outside the project".into()),
                }
            }
            let mut normalized = PathBuf::from("/");
            for part in abs {
                normalized.push(part);
            }
            let rel = normalized
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .ok()
                .or_else(|| {
                    #[cfg(target_os = "macos")]
                    {
                        if root.starts_with("/private")
                            && (normalized.starts_with("/var")
                                || normalized.starts_with("/tmp")
                                || normalized.starts_with("/etc"))
                        {
                            if let Ok(tail) = normalized.strip_prefix("/") {
                                return Path::new("/private")
                                    .join(tail)
                                    .strip_prefix(root)
                                    .map(Path::to_path_buf)
                                    .ok();
                            }
                        }
                    }
                    None
                })
                .ok_or_else(|| "Symlink points outside the project".to_string())?;
            let mut parts = Vec::new();
            for component in rel.components() {
                match component {
                    Component::CurDir => {}
                    Component::Normal(part) => parts.push(part.to_os_string()),
                    Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                        return Err("Symlink points outside the project".into());
                    }
                }
            }
            return Ok(parts);
        }

        let mut parts = parent_parts.to_vec();
        for component in target.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    if parts.pop().is_none() {
                        return Err("Symlink points outside the project".into());
                    }
                }
                Component::Normal(part) => parts.push(part.to_os_string()),
                Component::RootDir | Component::Prefix(_) => {
                    return Err("Symlink points outside the project".into());
                }
            }
        }
        Ok(parts)
    }

    fn create_file(dir: &File, name: &CStr) -> Result<File, String> {
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_WRONLY | libc::O_CLOEXEC,
                0o644,
            )
        };
        owned_fd(fd)
    }

    fn owned_fd(fd: libc::c_int) -> Result<File, String> {
        if fd < 0 {
            return Err(io_message(std::io::Error::last_os_error()));
        }
        // SAFETY: fd is a fresh descriptor from openat/open, and File closes it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn mkdir(dir: &File, name: &CStr) -> Result<(), String> {
        let rc = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) };
        if rc != 0 {
            return Err(io_message(std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn exists(dir: &File, name: &CStr) -> Option<String> {
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        let rc = unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) };
        if rc == 0 {
            Some(EXISTS.into())
        } else {
            None
        }
    }

    fn rename_exclusive(dir: &File, from: &CStr, to: &CStr) -> Result<(), String> {
        // Linux and macOS refuse to replace via renameat2 / renameatx_np. Other Unix has no
        // exclusive flag, so reject an existing destination before renameat.
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        if exists(dir, to).is_some() {
            return Err(EXISTS.into());
        }
        let rc = rename_no_replace(dir, from, to);
        if rc != 0 {
            return Err(io_message(std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn rename_replace(dir: &File, from: &CStr, to: &CStr) -> Result<(), String> {
        // SAFETY: both names are NUL-terminated and the descriptor is a directory we opened.
        let rc = unsafe { libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn rename_no_replace(dir: &File, from: &CStr, to: &CStr) -> libc::c_int {
        // SAFETY: names are NUL-terminated; RENAME_NOREPLACE refuses to clobber the destination.
        unsafe {
            libc::renameat2(
                dir.as_raw_fd(),
                from.as_ptr(),
                dir.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        }
    }

    #[cfg(target_os = "macos")]
    fn rename_no_replace(dir: &File, from: &CStr, to: &CStr) -> libc::c_int {
        // SAFETY: names are NUL-terminated; RENAME_EXCL refuses to clobber the destination.
        unsafe {
            libc::renameatx_np(
                dir.as_raw_fd(),
                from.as_ptr(),
                dir.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn rename_no_replace(dir: &File, from: &CStr, to: &CStr) -> libc::c_int {
        // SAFETY: names are NUL-terminated and the descriptor is the parent directory.
        // The caller already rejected an existing destination.
        unsafe { libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) }
    }

    fn delete_at(root: &Path, dir: &File, name: &CStr) -> Result<(), String> {
        match node_kind(dir, name)? {
            // Unlink the directory entry. unlinkat does not follow a symlink, so the target stays.
            Node::Symlink | Node::File | Node::Other => unlink(dir, name, false),
            Node::Directory => {
                let child = openat_dir(dir, name)?;
                confirm_inside(root, &child)?;
                remove_children(root, &child)?;
                unlink(dir, name, true)
            }
        }
    }

    enum Node {
        Directory,
        Symlink,
        File,
        Other,
    }

    fn node_kind(dir: &File, name: &CStr) -> Result<Node, String> {
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        let rc = unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let kind = stat.st_mode & libc::S_IFMT;
        if kind == libc::S_IFLNK {
            Ok(Node::Symlink)
        } else if kind == libc::S_IFDIR {
            Ok(Node::Directory)
        } else if kind == libc::S_IFREG {
            Ok(Node::File)
        } else {
            Ok(Node::Other)
        }
    }

    fn unlink(dir: &File, name: &CStr, directory: bool) -> Result<(), String> {
        let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: name is NUL-terminated. AT_REMOVEDIR removes an empty directory entry, not a link target.
        let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    fn remove_children(root: &Path, dir: &File) -> Result<(), String> {
        let dup = unsafe { libc::dup(dir.as_raw_fd()) };
        if dup < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        // SAFETY: dup is a live descriptor. fdopendir takes ownership of it.
        let listing = unsafe { libc::fdopendir(dup) };
        if listing.is_null() {
            unsafe { libc::close(dup) };
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut names = Vec::new();
        loop {
            clear_errno();
            // SAFETY: listing is an open DIR from fdopendir, and we copy the name before the next read.
            let entry = unsafe { libc::readdir(listing) };
            if entry.is_null() {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error().unwrap_or(0) != 0 {
                    unsafe { libc::closedir(listing) };
                    return Err(error.to_string());
                }
                break;
            }
            // SAFETY: readdir's d_name is a NUL-terminated name valid until the next readdir.
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            names.push(name.to_owned());
        }
        // SAFETY: listing came from fdopendir and has not been closed.
        unsafe { libc::closedir(listing) };
        for name in names {
            match node_kind(dir, &name)? {
                Node::Symlink | Node::File | Node::Other => unlink(dir, &name, false)?,
                Node::Directory => {
                    let child = openat_dir(dir, &name)?;
                    confirm_inside(root, &child)?;
                    remove_children(root, &child)?;
                    unlink(dir, &name, true)?;
                }
            }
        }
        Ok(())
    }

    fn read_text(file: &mut File) -> Result<String, String> {
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("Only regular text files can be edited.".into());
        }
        if meta.len() > FILE_LIMIT as u64 {
            return Err("File exceeds the 128 KiB preview limit".into());
        }
        let mut bytes = Vec::new();
        file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() > FILE_LIMIT {
            return Err("File exceeds the 128 KiB preview limit".into());
        }
        if bytes.contains(&0) {
            return Err("Binary files cannot be edited as text.".into());
        }
        String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".into())
    }

    fn io_message(error: std::io::Error) -> String {
        match error.raw_os_error() {
            Some(code) if code == libc::ELOOP => SYMLINK.into(),
            Some(code) if code == libc::EEXIST => EXISTS.into(),
            Some(code) if code == libc::ENOTDIR => "Not a directory".into(),
            _ => error.to_string(),
        }
    }

    #[cfg(target_os = "linux")]
    fn clear_errno() {
        // SAFETY: __errno_location is thread-local and the write is a single c_int.
        unsafe { *libc::__errno_location() = 0 };
    }

    #[cfg(target_os = "macos")]
    fn clear_errno() {
        // SAFETY: __error is thread-local and the write is a single c_int.
        unsafe { *libc::__error() = 0 };
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn clear_errno() {}

    #[cfg(target_os = "macos")]
    fn opened_path(file: &File) -> Option<PathBuf> {
        let mut buffer = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH writes at most PATH_MAX bytes, NUL-terminated, into the buffer.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
            return None;
        }
        let len = buffer.iter().position(|byte| *byte == 0)?;
        Some(PathBuf::from(OsStr::from_bytes(&buffer[..len])))
    }

    #[cfg(target_os = "linux")]
    fn opened_path(file: &File) -> Option<PathBuf> {
        fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn opened_path(_file: &File) -> Option<PathBuf> {
        None
    }

    fn confirm_inside(root: &Path, file: &File) -> Result<(), String> {
        let root = canonical_root(root)?;
        confirm_inside_canonical(&root, file)
    }

    fn confirm_inside_canonical(root: &Path, file: &File) -> Result<(), String> {
        let Some(opened) = opened_path(file) else {
            return if cfg!(any(target_os = "linux", target_os = "macos")) {
                Err("Could not confirm the project path.".into())
            } else {
                Ok(())
            };
        };
        let opened = fs::canonicalize(&opened).unwrap_or(opened);
        if opened.starts_with(root) {
            Ok(())
        } else {
            Err(ESCAPE.into())
        }
    }
}

#[cfg(unix)]
pub(super) use unix_edit::{open_readable_file, open_readable_file_with};
#[cfg(unix)]
use unix_edit::{manage_unix, write_unix};

#[cfg(windows)]
fn open_pinned_parent(
    root: &Path,
    dir_parts: &[String],
) -> Result<(crate::checkout::CheckoutDir, PathBuf), String> {
    use std::ffi::OsStr;
    let root_dir = crate::checkout::open_checkout_dir(root)?;
    let root_canonical = root_dir.canonical_path().to_path_buf();
    let mut parent = root_dir;
    for part in dir_parts {
        parent = parent.open_child(OsStr::new(part)).map_err(|error| {
            if error == crate::checkout::NOT_REGULAR {
                SYMLINK.to_owned()
            } else {
                error
            }
        })?;
        let resolved = parent.canonical_path();
        if !resolved.starts_with(&root_canonical) || path_has_git_component(resolved) {
            return Err(ESCAPE.into());
        }
    }
    Ok((parent, root_canonical))
}

#[cfg(windows)]
fn windows_remove_dir_contents(
    root_canonical: &Path,
    dir: &crate::checkout::CheckoutDir,
    depth: usize,
) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    if depth > 256 {
        return Err(ESCAPE.into());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(dir.canonical_path()).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == "." || name == ".." {
            continue;
        }
        names.push(name);
    }
    for name in names {
        if Path::new(&name).components().count() != 1
            || !matches!(
                Path::new(&name).components().next(),
                Some(Component::Normal(_))
            )
        {
            return Err(ESCAPE.into());
        }
        let child_path = dir.canonical_path().join(&name);
        let handle = fs::OpenOptions::new()
            .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&child_path)
            .map_err(|e| e.to_string())?;
        let dir_live = crate::checkout::CheckoutDir::windows_final_path(&dir.pin.file)
            .map_err(|e| e.to_string())?;
        let resolved = crate::checkout::CheckoutDir::windows_final_path(&handle)
            .map_err(|e| e.to_string())?;
        if dir_live != dir.canonical_path()
            || resolved.parent() != Some(dir.canonical_path())
            || !resolved.starts_with(root_canonical)
        {
            return Err(ESCAPE.into());
        }
        let meta = handle.metadata().map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            // Never descend into a symlink or NTFS junction; delete only the entry itself.
            crate::checkout::delete_by_handle(&handle)?;
            continue;
        }
        drop(handle);
        let sub = dir.open_child(&name).map_err(|error| {
            if error == crate::checkout::NOT_REGULAR {
                SYMLINK.to_owned()
            } else {
                error
            }
        })?;
        if !sub.canonical_path().starts_with(root_canonical) {
            return Err(ESCAPE.into());
        }
        windows_remove_dir_contents(root_canonical, &sub, depth + 1)?;
        drop(sub);
        let del_handle = fs::OpenOptions::new()
            .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&child_path)
            .map_err(|e| e.to_string())?;
        dir.pin
            .verify(&del_handle)
            .map_err(|_| SYMLINK.to_owned())?;
        let del_meta = del_handle.metadata().map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&del_meta) || !del_meta.is_dir() {
            return Err(SYMLINK.into());
        }
        crate::checkout::delete_by_handle(&del_handle)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn open_regular_fallback(root: &Path, path: &str, not_regular: &str) -> Result<File, String> {
    let parts = normalized_relative_components(path)?;
    let target = editable_path(root, path)?;
    let meta = fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&meta) {
        return Err(SYMLINK.into());
    }
    if !meta.is_file() {
        return Err(not_regular.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        let (dir_parts, leaf) = (&parts[..parts.len() - 1], &parts[parts.len() - 1]);
        let (parent, root_canonical) = open_pinned_parent(root, dir_parts)?;
        let candidate = parent.canonical_path().join(leaf);
        // Deny delete sharing while opening the leaf so no verified segment can be swapped.
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&candidate)
            .map_err(|e| e.to_string())?;
        parent.pin.verify(&handle).map_err(|_| SYMLINK.to_owned())?;
        let meta = handle.metadata().map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&meta) {
            return Err(SYMLINK.into());
        }
        let resolved = crate::checkout::CheckoutDir::windows_final_path(&handle)
            .map_err(|e| e.to_string())?;
        if !resolved.starts_with(&root_canonical) || path_has_git_component(&resolved) {
            return Err(ESCAPE.into());
        }
        if !meta.is_file() {
            return Err(not_regular.into());
        }
        Ok(handle)
    }
    #[cfg(not(windows))]
    {
        let _ = parts;
        let file = File::open(&target).map_err(|e| e.to_string())?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err(not_regular.into());
        }
        Ok(file)
    }
}

#[cfg(any(not(unix), test))]
fn editable_path(root: &Path, path: &str) -> Result<PathBuf, String> {
    validate_relative(path)?;
    let target = scoped_path(root, path)?;
    let mut ancestor = target.as_path();
    while ancestor != root {
        if fs::symlink_metadata(ancestor).is_ok_and(|meta| is_symlink_or_reparse(&meta)) {
            return Err(SYMLINK.into());
        }
        ancestor = ancestor.parent().ok_or(ESCAPE)?;
    }
    Ok(target)
}

#[cfg(windows)]
fn manage_fallback(
    root: &Path,
    action: &str,
    path: &str,
    name: Option<&str>,
) -> Result<String, String> {
    use std::ffi::OsStr;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let parts = normalized_relative_components(path)?;
    let root = canonical_root(root)?;
    let (dir_parts, leaf) = (&parts[..parts.len() - 1], &parts[parts.len() - 1]);
    let (parent, root_canonical) = open_pinned_parent(&root, dir_parts)?;
    let target = parent.canonical_path().join(leaf);
    if path_has_git_component(&target) {
        return Err(ESCAPE.into());
    }

    match action {
        "new-file" => {
            if let Ok(meta) = fs::symlink_metadata(&target) {
                return Err(if is_symlink_or_reparse(&meta) {
                    SYMLINK.into()
                } else {
                    EXISTS.into()
                });
            }
            let file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&target)
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        EXISTS.to_owned()
                    } else {
                        e.to_string()
                    }
                })?;
            parent.pin.verify(&file).map_err(|_| SYMLINK.to_owned())?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) {
                return Err(SYMLINK.into());
            }
        }
        "new-folder" => {
            if let Ok(meta) = fs::symlink_metadata(&target) {
                return Err(if is_symlink_or_reparse(&meta) {
                    SYMLINK.into()
                } else {
                    EXISTS.into()
                });
            }
            fs::create_dir(&target).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    EXISTS.to_owned()
                } else {
                    e.to_string()
                }
            })?;
            let created = parent.open_child(OsStr::new(leaf)).map_err(|error| {
                if error == crate::checkout::NOT_REGULAR {
                    SYMLINK.to_owned()
                } else {
                    error
                }
            })?;
            if !created.canonical_path().starts_with(&root_canonical)
                || path_has_git_component(created.canonical_path())
            {
                return Err(ESCAPE.into());
            }
        }
        "rename" => {
            let name = name.ok_or(NAME)?;
            if !leaf_ok(name) {
                return Err(NAME.into());
            }
            let renamed = if dir_parts.is_empty() {
                name.to_string()
            } else {
                format!("{}/{name}", dir_parts.join("/"))
            };
            validate_relative(&renamed)?;
            if leaf == name {
                return Ok(path.into());
            }
            let destination = parent.canonical_path().join(name);
            if path_has_git_component(&destination) {
                return Err(ESCAPE.into());
            }
            match fs::symlink_metadata(&destination) {
                Ok(meta) if is_symlink_or_reparse(&meta) => return Err(SYMLINK.into()),
                Ok(_) => return Err(EXISTS.into()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
            let source_handle = fs::OpenOptions::new()
                .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
                .open(&target)
                .map_err(|e| e.to_string())?;
            parent
                .pin
                .verify(&source_handle)
                .map_err(|_| SYMLINK.to_owned())?;
            let source_meta = source_handle.metadata().map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&source_meta) {
                return Err(SYMLINK.into());
            }
            let resolved = crate::checkout::CheckoutDir::windows_final_path(&source_handle)
                .map_err(|e| e.to_string())?;
            if !resolved.starts_with(&root_canonical) || path_has_git_component(&resolved) {
                return Err(ESCAPE.into());
            }
            crate::checkout::rename_by_handle(&source_handle, &parent.pin, name, false)?;
            return Ok(renamed);
        }
        "delete" => {
            let handle = fs::OpenOptions::new()
                .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
                .open(&target)
                .map_err(|e| e.to_string())?;
            let parent_live = crate::checkout::CheckoutDir::windows_final_path(&parent.pin.file)
                .map_err(|e| e.to_string())?;
            let resolved = crate::checkout::CheckoutDir::windows_final_path(&handle)
                .map_err(|e| e.to_string())?;
            if parent_live != parent.canonical_path()
                || resolved.parent() != Some(parent.canonical_path())
                || !resolved.starts_with(&root_canonical)
                || path_has_git_component(&resolved)
            {
                return Err(ESCAPE.into());
            }
            let meta = handle.metadata().map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                // Remove only the link/reparse point or file itself without following it.
                crate::checkout::delete_by_handle(&handle)?;
            } else {
                drop(handle);
                let dir = parent.open_child(OsStr::new(leaf)).map_err(|error| {
                    if error == crate::checkout::NOT_REGULAR {
                        SYMLINK.to_owned()
                    } else {
                        error
                    }
                })?;
                if !dir.canonical_path().starts_with(&root_canonical)
                    || path_has_git_component(dir.canonical_path())
                {
                    return Err(ESCAPE.into());
                }
                windows_remove_dir_contents(&root_canonical, &dir, 0)?;
                drop(dir);
                let dir_handle = fs::OpenOptions::new()
                    .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
                    .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
                    .open(&target)
                    .map_err(|e| e.to_string())?;
                parent
                    .pin
                    .verify(&dir_handle)
                    .map_err(|_| SYMLINK.to_owned())?;
                let dir_meta = dir_handle.metadata().map_err(|e| e.to_string())?;
                if is_symlink_or_reparse(&dir_meta) || !dir_meta.is_dir() {
                    return Err(SYMLINK.into());
                }
                crate::checkout::delete_by_handle(&dir_handle)?;
            }
        }
        _ => return Err("Unknown file operation.".into()),
    }
    Ok(path.into())
}

#[cfg(all(not(unix), not(windows)))]
fn remove_dir_no_follow(dir: &Path, depth: usize) -> Result<(), String> {
    if depth > 256 {
        return Err(ESCAPE.into());
    }
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let child = entry.path();
        let meta = fs::symlink_metadata(&child).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            fs::remove_file(&child).map_err(|e| e.to_string())?;
        } else {
            remove_dir_no_follow(&child, depth + 1)?;
            fs::remove_dir(&child).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(all(not(unix), not(windows)))]
fn manage_fallback(
    root: &Path,
    action: &str,
    path: &str,
    name: Option<&str>,
) -> Result<String, String> {
    let parts = normalized_relative_components(path)?;
    let root = canonical_root(root)?;
    let target = editable_path(&root, path)?;
    match action {
        "new-file" => {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(|e| e.to_string())?;
        }
        "new-folder" => fs::create_dir(&target).map_err(|e| e.to_string())?,
        "rename" => {
            let name = name.ok_or(NAME)?;
            if !leaf_ok(name) {
                return Err(NAME.into());
            }
            let dir_parts = &parts[..parts.len() - 1];
            let renamed = if dir_parts.is_empty() {
                name.to_string()
            } else {
                format!("{}/{name}", dir_parts.join("/"))
            };
            let destination = editable_path(&root, &renamed)?;
            if target == destination {
                return Ok(path.into());
            }
            if fs::symlink_metadata(&destination).is_ok() {
                return Err(EXISTS.into());
            }
            fs::rename(&target, &destination).map_err(|e| e.to_string())?;
            return Ok(renamed);
        }
        "delete" => {
            let meta = fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) {
                fs::remove_file(&target).map_err(|e| e.to_string())?;
            } else if meta.is_dir() {
                remove_dir_no_follow(&target, 0)?;
                fs::remove_dir(&target).map_err(|e| e.to_string())?;
            } else {
                fs::remove_file(&target).map_err(|e| e.to_string())?;
            }
        }
        _ => return Err("Unknown file operation.".into()),
    }
    Ok(path.into())
}

#[cfg(windows)]
fn windows_set_readonly_by_handle(
    file: &File,
    current_attributes: u32,
    readonly: bool,
) -> Result<(), String> {
    const FILE_BASIC_INFO_CLASS: i32 = 0;
    const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
    #[repr(C)]
    struct BasicInfo {
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
    }
    let attributes = if readonly {
        current_attributes | FILE_ATTRIBUTE_READONLY
    } else {
        current_attributes & !FILE_ATTRIBUTE_READONLY
    };
    let info = BasicInfo {
        creation_time: 0,
        last_access_time: 0,
        last_write_time: 0,
        change_time: 0,
        file_attributes: attributes,
    };
    crate::checkout::set_file_information(
        file,
        FILE_BASIC_INFO_CLASS,
        (&info as *const BasicInfo).cast(),
        std::mem::size_of::<BasicInfo>() as u32,
    )
}

#[cfg(windows)]
fn write_fallback(root: &Path, path: &str, content: &str, expected: &str) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const DELETE: u32 = 0x0001_0000;
    const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;

    let parts = normalized_relative_components(path)?;
    let (dir_parts, leaf) = (&parts[..parts.len() - 1], &parts[parts.len() - 1]);

    // Pin the checkout root and every ancestor directory with delete-deny handles and
    // reparse-point checks so no parent can be swapped for a symlink or junction mid-write.
    let (parent, root_canonical) = open_pinned_parent(root, dir_parts)?;

    let identity = |info: &crate::checkout::WindowsFileInfo| {
        (info.volume, info.index_high, info.index_low)
    };
    let candidate = parent.canonical_path().join(leaf);
    let open_target = || -> Result<(File, crate::checkout::WindowsFileInfo), String> {
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&candidate)
            .map_err(|e| e.to_string())?;
        parent.pin.verify(&file).map_err(|_| SYMLINK.to_owned())?;
        let info = crate::checkout::windows_file_info(&file)?;
        if info.attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(SYMLINK.into());
        }
        let resolved = crate::checkout::CheckoutDir::windows_final_path(&file)
            .map_err(|e| e.to_string())?;
        if !resolved.starts_with(&root_canonical) || path_has_git_component(&resolved) {
            return Err(ESCAPE.into());
        }
        if info.attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
            || !file.metadata().map_err(|e| e.to_string())?.is_file()
        {
            return Err(SYMLINK.into());
        }
        Ok((file, info))
    };

    let (mut current, orig_info) = open_target()?;
    let orig_id = identity(&orig_info);
    let readonly = orig_info.attributes & FILE_ATTRIBUTE_READONLY != 0;
    if read_text_file(&mut current)? != expected {
        return Err(STALE.into());
    }

    let tmp_name = format!(".pandacode-save-{}", uuid::Uuid::new_v4());
    let tmp_path = parent.canonical_path().join(&tmp_name);
    let mut tmp_file = fs::OpenOptions::new()
        .write(true)
        .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| e.to_string())?;
    let mut published = false;
    let result = (|| -> Result<(), String> {
        parent
            .pin
            .verify(&tmp_file)
            .map_err(|_| SYMLINK.to_owned())?;
        let tmp_info = crate::checkout::windows_file_info(&tmp_file)?;
        if tmp_info.attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(SYMLINK.into());
        }
        tmp_file
            .write_all(content.as_bytes())
            .map_err(|e| e.to_string())?;
        tmp_file.sync_all().map_err(|e| e.to_string())?;

        // Re-verify pinned handle identity and content before releasing it for handle rename.
        parent
            .pin
            .verify(&current)
            .map_err(|_| SYMLINK.to_owned())?;
        let live_info = crate::checkout::windows_file_info(&current)?;
        if live_info.attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || identity(&live_info) != orig_id
        {
            return Err(STALE.into());
        }
        current
            .seek(SeekFrom::Start(0))
            .map_err(|e| e.to_string())?;
        if read_text_file(&mut current)? != expected {
            return Err(STALE.into());
        }
        drop(current);

        // Final no-follow identity and content check immediately before handle-bound replace.
        let (mut live, final_info) = open_target()?;
        if identity(&final_info) != orig_id {
            return Err(STALE.into());
        }
        if read_text_file(&mut live)? != expected {
            return Err(STALE.into());
        }
        drop(live);

        crate::checkout::rename_by_handle(&tmp_file, &parent.pin, leaf, true)?;
        published = true;
        if readonly {
            windows_set_readonly_by_handle(&tmp_file, tmp_info.attributes, true)?;
        }
        tmp_file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() && !published {
        let _ = crate::checkout::delete_by_handle(&tmp_file);
    }
    result
}

#[cfg(windows)]
fn read_text_file(file: &mut File) -> Result<String, String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Only regular text files can be edited.".into());
    }
    if meta.len() > FILE_LIMIT as u64 {
        return Err("File exceeds the 128 KiB preview limit".into());
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > FILE_LIMIT || bytes.contains(&0) {
        return Err("Binary files cannot be edited as text.".into());
    }
    String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".into())
}

#[cfg(all(not(unix), not(windows)))]
fn write_fallback(root: &Path, path: &str, content: &str, expected: &str) -> Result<(), String> {
    let target = editable_path(root, path)?;
    let meta = fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(SYMLINK.into());
    }
    if read_text_path(&target)? != expected {
        return Err(STALE.into());
    }
    let mode = meta.permissions();
    let temporary = target.with_file_name(format!(".pandacode-save-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|e| e.to_string())?;
        file.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&fs::symlink_metadata(&target).map_err(|e| e.to_string())?) {
            return Err(SYMLINK.into());
        }
        if read_text_path(&target)? != expected {
            return Err(STALE.into());
        }
        file.set_permissions(mode).map_err(|e| e.to_string())?;
        fs::rename(&temporary, &target).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(all(not(unix), not(windows)))]
fn read_text_path(path: &Path) -> Result<String, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(SYMLINK.into());
    }
    if meta.len() > FILE_LIMIT as u64 {
        return Err("File exceeds the 128 KiB preview limit".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > FILE_LIMIT as u64 {
        return Err("Only regular text files can be edited.".into());
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > FILE_LIMIT || bytes.contains(&0) {
        return Err("Binary files cannot be edited as text.".into());
    }
    String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pandacode-explorer-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn explorer_manages_entries_without_overwriting() {
        let f = Fixture::new();
        let root = &f.0;
        manage_entry(root, "new-folder", "assets", None).unwrap();
        for name in ["code.ts", "config", "image.png", "report.pdf"] {
            let path = format!("assets/{name}");
            manage_entry(root, "new-file", &path, None).unwrap();
            assert!(manage_entry(root, "new-file", &path, None).is_err());
        }
        fs::write(root.join("assets/image.png"), [0, 137, 80]).unwrap();
        assert!(manage_entry(root, "rename", "assets/code.ts", Some("image.png")).is_err());
        assert_eq!(manage_entry(root, "rename", "assets", Some("media")).unwrap(), "media");
        assert_eq!(fs::read(root.join("media/image.png")).unwrap(), [0, 137, 80]);
        manage_entry(root, "delete", "media", None).unwrap();
        assert!(!root.join("media").exists());
    }

    #[test]
    fn explorer_saves_text_and_rejects_stale_edits() {
        let f = Fixture::new();
        let root = &f.0;
        manage_entry(root, "new-file", "notes.md", None).unwrap();
        let before = file_stamp(root, "notes.md").unwrap();
        write_file(root, "notes.md", "# Hello 🐼\n", "").unwrap();
        assert_ne!(before, file_stamp(root, "notes.md").unwrap());
        assert!(write_file(root, "notes.md", "lost", "").unwrap_err().contains("changed on disk"));
        assert_eq!(read_file_text(root, "notes.md"), "# Hello 🐼\n");
        assert!(write_file(root, "notes.md", &"x".repeat(FILE_LIMIT + 1), "# Hello 🐼\n").is_err());
        assert!(write_file(root, "notes.md", "\0", "# Hello 🐼\n").is_err());
        assert!(root.read_dir().unwrap().all(|entry| {
            !entry.unwrap().file_name().to_string_lossy().starts_with(".pandacode-save-")
        }));
    }

    fn read_file_text(root: &Path, path: &str) -> String {
        fs::read_to_string(root.join(path)).unwrap()
    }

    #[test]
    fn explorer_rejects_project_root_and_escape_paths() {
        let f = Fixture::new();
        for path in ["", ".", "..", "../outside", ".git/config", ".Git/HEAD", "/tmp/outside", "foo/../../etc/passwd", "notes\0.md"] {
            for action in ["new-file", "new-folder", "rename", "delete"] {
                assert!(manage_entry(&f.0, action, path, Some("renamed")).is_err(), "{action}: {path}");
            }
            assert!(write_file(&f.0, path, "x", "").is_err(), "{path}");
            assert!(openable_file(&f.0, path).is_err(), "{path}");
        }
        assert!(manage_entry(&f.0, "rename", "a", Some(".git")).is_err());
        assert!(manage_entry(&f.0, "rename", "a", Some("..")).is_err());
        #[cfg(unix)]
        {
            fs::create_dir(f.0.join("real")).unwrap();
            std::os::unix::fs::symlink(f.0.join("real"), f.0.join("link")).unwrap();
            assert!(manage_entry(&f.0, "new-file", "link/file", None).is_err());
            // Removing the link unlinks that entry and leaves the directory it pointed at.
            manage_entry(&f.0, "delete", "link", None).unwrap();
            assert!(f.0.join("real").exists());
            assert!(!f.0.join("link").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn explorer_does_not_follow_symlinks_out_of_the_project() {
        let f = Fixture::new();
        let root = &f.0;
        let outside = std::env::temp_dir().join(format!("pandacode-explorer-outside-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("escape.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape-dir")).unwrap();
        assert!(write_file(root, "escape.txt", "pwned", "secret").is_err());
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
        assert!(manage_entry(root, "new-file", "escape-dir/pwned.txt", None).is_err());
        assert!(!outside.join("pwned.txt").exists());
        assert!(openable_file(root, "escape.txt").is_err());
        manage_entry(root, "delete", "escape.txt", None).unwrap();
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
        assert!(!root.join("escape.txt").exists());
        manage_entry(root, "new-folder", "box", None).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("box/link")).unwrap();
        manage_entry(root, "delete", "box", None).unwrap();
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
        assert!(!root.join("box").exists());
        let _ = fs::remove_dir_all(&outside);
    }

    #[cfg(unix)]
    #[test]
    fn write_file_refuses_symlinks_to_checkout_root_design_doc() {
        let f = Fixture::new();
        let root = &f.0;
        fs::write(root.join("DESIGN.md"), "# Design\n").unwrap();
        fs::write(root.join("notes.txt"), "hello\n").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        std::os::unix::fs::symlink("DESIGN.md", root.join("alias.md")).unwrap();
        std::os::unix::fs::symlink("../DESIGN.md", root.join("sub/design.md")).unwrap();
        std::os::unix::fs::symlink(".", root.join("dir-link")).unwrap();
        std::os::unix::fs::symlink("notes.txt", root.join("notes-link.txt")).unwrap();

        for link in ["alias.md", "sub/design.md", "dir-link/DESIGN.md"] {
            let err = write_file(root, link, "# Overwritten\n", "# Design\n").unwrap_err();
            assert_eq!(err, super::super::DESIGN_DOC_SYMLINK, "{link}");
        }
        // On case-sensitive volumes, also verify a root-level `design.md -> DESIGN.md` symlink.
        match std::os::unix::fs::symlink("DESIGN.md", root.join("design.md")) {
            Ok(()) => {
                let err = write_file(root, "design.md", "# Overwritten\n", "# Design\n").unwrap_err();
                assert_eq!(err, super::super::DESIGN_DOC_SYMLINK);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("unexpected symlink error: {error}"),
        }
        assert_eq!(fs::read_to_string(root.join("DESIGN.md")).unwrap(), "# Design\n");

        // Normal symlinks to non-DESIGN.md files keep their existing explorer refusal.
        let err = write_file(root, "notes-link.txt", "changed\n", "hello\n").unwrap_err();
        assert_eq!(err, SYMLINK);
        assert_eq!(fs::read_to_string(root.join("notes.txt")).unwrap(), "hello\n");
    }

    #[cfg(unix)]
    #[test]
    fn file_stamp_refuses_symlinks_to_checkout_root_design_doc_and_outside_targets() {
        let f = Fixture::new();
        let root = &f.0;
        let outside =
            std::env::temp_dir().join(format!("pandacode-stamp-outside-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "secret\n").unwrap();
        fs::write(root.join("DESIGN.md"), "# Design\n").unwrap();
        fs::write(root.join("notes.txt"), "hello\n").unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/inner.txt"), "inner\n").unwrap();

        std::os::unix::fs::symlink("DESIGN.md", root.join("alias.md")).unwrap();
        std::os::unix::fs::symlink("../DESIGN.md", root.join("sub/design.md")).unwrap();
        std::os::unix::fs::symlink(".", root.join("dir-link")).unwrap();
        std::os::unix::fs::symlink("notes.txt", root.join("notes-link.txt")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("escape.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape-dir")).unwrap();

        // Regular files succeed and report len:mtime_ns from the opened fd.
        for regular in ["notes.txt", "sub/inner.txt"] {
            let stamp = file_stamp(root, regular).unwrap();
            let meta = fs::metadata(root.join(regular)).unwrap();
            let modified = meta
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap();
            assert_eq!(stamp, format!("{}:{}", meta.len(), modified.as_nanos()), "{regular}");
        }

        // Leaf, subdir, and ancestor-dir symlinks to checkout-root DESIGN.md return DESIGN_DOC_SYMLINK.
        for link in ["alias.md", "sub/design.md", "dir-link/DESIGN.md"] {
            let err = file_stamp(root, link).unwrap_err();
            assert_eq!(err, super::super::DESIGN_DOC_SYMLINK, "{link}");
        }
        match std::os::unix::fs::symlink("DESIGN.md", root.join("design.md")) {
            Ok(()) => {
                let err = file_stamp(root, "design.md").unwrap_err();
                assert_eq!(err, super::super::DESIGN_DOC_SYMLINK);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("unexpected symlink error: {error}"),
        }

        // Outside-checkout leaf and ancestor-dir symlinks are refused.
        assert!(file_stamp(root, "escape.txt").is_err());
        assert!(file_stamp(root, "escape-dir/secret.txt").is_err());

        // Ordinary in-project symlinks (leaf and ancestor dir) are also refused via O_NOFOLLOW.
        assert_eq!(file_stamp(root, "notes-link.txt").unwrap_err(), SYMLINK);
        assert_eq!(file_stamp(root, "dir-link/notes.txt").unwrap_err(), SYMLINK);

        // Directories and FIFOs are refused without blocking.
        assert!(file_stamp(root, "sub").is_err());
        let status = std::process::Command::new("mkfifo")
            .arg(root.join("pipe.txt"))
            .status()
            .unwrap();
        assert!(status.success());
        let (done, finished) = std::sync::mpsc::channel();
        let root_clone = root.clone();
        std::thread::spawn(move || {
            let _ = done.send(file_stamp(&root_clone, "pipe.txt"));
        });
        let fifo_result = finished
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a FIFO blocked file_stamp");
        assert!(fifo_result.is_err());

        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn normalized_relative_components_splits_backslashes_and_rejects_git_and_escapes() {
        assert_eq!(
            normalized_relative_components(r"junc\config").unwrap(),
            vec!["junc", "config"]
        );
        assert_eq!(
            normalized_relative_components(r"a\b/c\d.txt").unwrap(),
            vec!["a", "b", "c", "d.txt"]
        );
        for bad in [
            "",
            ".",
            "..",
            r".\notes.md",
            r"junc\..\outside",
            r"junc\.git\config",
            r"junc\.Git\HEAD",
            r".GIT\config",
            r"\etc\passwd",
            r"C:\Windows\win.ini",
            "notes\0.md",
        ] {
            assert!(
                normalized_relative_components(bad).is_err(),
                "expected rejection for {bad}"
            );
        }
    }

    #[test]
    fn path_has_git_component_rejects_intermediate_and_leaf_git() {
        for blocked in [
            Path::new("/repo/.git/config"),
            Path::new("/repo/sub/.Git/HEAD"),
            Path::new("/repo/.GIT"),
            Path::new(".git/objects/pack"),
        ] {
            assert!(path_has_git_component(blocked), "expected .git detection for {blocked:?}");
        }
        for allowed in [
            Path::new("/repo/src/git.rs"),
            Path::new("/repo/.github/workflows/ci.yml"),
            Path::new("/repo/docs/DESIGN.md"),
        ] {
            assert!(!path_has_git_component(allowed), "unexpected .git detection for {allowed:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn editable_path_and_is_symlink_or_reparse_reject_ancestor_and_leaf_symlinks() {
        let f = Fixture::new();
        let root = &f.0;
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "[core]\n").unwrap();
        fs::write(root.join("notes.txt"), "hello\n").unwrap();
        fs::write(root.join("sub/inner.txt"), "inner\n").unwrap();
        std::os::unix::fs::symlink("notes.txt", root.join("leaf-link.txt")).unwrap();
        std::os::unix::fs::symlink("sub", root.join("dir-link")).unwrap();
        std::os::unix::fs::symlink(".git/config", root.join("git-alias.txt")).unwrap();

        assert!(!is_symlink_or_reparse(&fs::symlink_metadata(root.join("notes.txt")).unwrap()));
        assert!(!is_symlink_or_reparse(&fs::symlink_metadata(root.join("sub")).unwrap()));
        assert!(is_symlink_or_reparse(&fs::symlink_metadata(root.join("leaf-link.txt")).unwrap()));
        assert!(is_symlink_or_reparse(&fs::symlink_metadata(root.join("dir-link")).unwrap()));

        assert_eq!(editable_path(root, "sub/inner.txt").unwrap(), root.join("sub/inner.txt"));
        assert_eq!(editable_path(root, "leaf-link.txt").unwrap_err(), SYMLINK);
        assert_eq!(editable_path(root, "dir-link/inner.txt").unwrap_err(), SYMLINK);
        assert!(openable_file(root, "git-alias.txt").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn copy_path_rejects_symlinks_into_git_case_insensitively() {
        let f = Fixture::new();
        let root = &f.0;
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "[core]\n").unwrap();
        fs::write(root.join("notes.txt"), "hello\n").unwrap();
        std::os::unix::fs::symlink(".git/config", root.join("git-config-link.txt")).unwrap();
        std::os::unix::fs::symlink("notes.txt", root.join("notes-link.txt")).unwrap();

        assert_eq!(
            manage_entry(root, "path", "git-config-link.txt", None).unwrap_err(),
            "Symlink points outside the project"
        );
        assert_eq!(
            manage_entry(root, "path", "notes-link.txt", None).unwrap(),
            root.join("notes.txt").to_string_lossy()
        );

        // Separate fixture with uppercase `.GIT` to test case-insensitive rejection on both
        // case-sensitive and case-preserving filesystems.
        let f_upper = Fixture::new();
        let upper_root = &f_upper.0;
        fs::create_dir_all(upper_root.join(".GIT")).unwrap();
        fs::write(upper_root.join(".GIT/config"), "[core]\n").unwrap();
        std::os::unix::fs::symlink(".GIT/config", upper_root.join("git-upper-link.txt")).unwrap();
        assert_eq!(
            manage_entry(upper_root, "path", "git-upper-link.txt", None).unwrap_err(),
            "Symlink points outside the project"
        );
    }
}
