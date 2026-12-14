use super::*;

#[cfg(not(unix))]
pub(in crate::local_models) fn open_text(root: &Path, hint: &str) -> Result<fs::File> {
    let path = workspace_path(root, hint, false)?;
    #[cfg(windows)]
    {
        let _parents = windows_files::pin_parents(root, &path)?;
        windows_files::open(root, &path, false).map_err(message)
    }
    #[cfg(not(windows))]
    {
        let input = fs::File::open(path).map_err(message)?;
        if !input.metadata().map_err(message)?.is_file() {
            return Err("Choose a regular text file.".into());
        }
        Ok(input)
    }
}

pub(super) fn read_text(
    input: fs::File,
    limit: usize,
    require_all: bool,
    secrets: &[String],
) -> Result<String> {
    let read_limit = limit
        .saturating_add(secret_overlap(secrets).max(CREDENTIAL_LOOKAHEAD))
        .saturating_add(4);
    let mut data = Vec::new();
    input
        .take(read_limit as u64)
        .read_to_end(&mut data)
        .map_err(message)?;
    if require_all && data.len() > limit {
        return Err("This file is too large to edit safely.".into());
    }
    if data.contains(&0) {
        return Err("This file is not UTF-8 text.".into());
    }
    let text = match std::str::from_utf8(&data) {
        Ok(text) => text,
        Err(error) if data.len() > limit && error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return Err("This file is not UTF-8 text.".into()),
    };
    if require_all {
        return Ok(text.to_owned());
    }
    Ok(redacted_prefix(
        text,
        limit,
        secrets.iter().map(String::as_str),
        data.len() == read_limit,
    ))
}

#[cfg(not(unix))]
pub(super) fn write_atomic(
    root: &Path,
    hint: &str,
    content: &str,
    expected: Option<&fs::Metadata>,
    require_absent: bool,
) -> Result<()> {
    let target = workspace_path(root, hint, true)?;
    if content.len() > EDIT_BYTES || target == root {
        return Err("Choose a file up to 2 MiB.".into());
    }
    #[cfg(windows)]
    let _parents = windows_files::pin_parents(root, &target)?;
    #[cfg(windows)]
    let metadata =
        || windows_files::open(root, &target, false).and_then(|handle| handle.metadata());
    #[cfg(not(windows))]
    let metadata = || fs::symlink_metadata(&target);
    let mode = match metadata() {
        Ok(meta) if meta.is_file() && !linked(&meta) => {
            if require_absent || expected.is_some_and(|before| {
                before.len() != meta.len() || before.modified().ok() != meta.modified().ok()
            }) {
                return Err("The workspace file changed during the edit.".into());
            }
            Some(meta.permissions())
        }
        Ok(_) => return Err("Choose a regular file to edit.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && expected.is_none() => None,
        Err(error) => return Err(message(error)),
    };
    let tmp = target.with_file_name(format!(".pandacode-write-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(windows)]
    {
        options.read(true);
        windows_files::flags(&mut options, false);
    }
    let result = (|| {
        let mut file = options.open(&tmp).map_err(message)?;
        #[cfg(windows)]
        windows_files::check(root, &file, false).map_err(message)?;
        file.write_all(content.as_bytes()).map_err(message)?;
        if let Some(mode) = mode {
            file.set_permissions(mode).map_err(message)?;
        }
        file.sync_all().map_err(message)?;
        if workspace_path(root, hint, true)? != target {
            return Err("The workspace path changed during the edit.".into());
        }
        #[cfg(windows)]
        match metadata() {
            Ok(current)
                if require_absent || expected.is_some_and(|before| {
                    before.len() != current.len()
                        || before.modified().ok() != current.modified().ok()
                }) =>
            {
                return Err("The workspace file changed during the edit.".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && expected.is_none() => {}
            Err(error) => return Err(message(error)),
        }
        fs::rename(&tmp, &target).map_err(message)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(windows)]
mod windows_files {
    use crate::local_models::tools::*;
    use std::{
        io,
        os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            FileFullDirectoryInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
            GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_FULL_DIR_INFO, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
    };

    pub(super) fn flags(options: &mut fs::OpenOptions, directory: bool) {
        let shares = FILE_SHARE_READ | FILE_SHARE_WRITE;
        options
            .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
            .share_mode(if directory {
                shares.0
            } else {
                (shares | FILE_SHARE_DELETE).0
            });
    }

    pub(super) fn open(root: &Path, path: &Path, directory: bool) -> io::Result<fs::File> {
        let mut options = fs::OpenOptions::new();
        options.read(true);
        flags(&mut options, directory);
        let handle = options.open(path)?;
        check(root, &handle, directory)?;
        Ok(handle)
    }

    pub(super) fn check(root: &Path, file: &fs::File, directory: bool) -> io::Result<()> {
        let handle = HANDLE(file.as_raw_handle());
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the file owns the handle and both output buffers are initialized and writable.
        unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(io::Error::other)?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) != directory
        {
            return Err(io::Error::other(
                "Workspace tools do not follow reparse points or special files.",
            ));
        }
        if !directory && info.nNumberOfLinks != 1 {
            return Err(io::Error::other(
                "Workspace tools cannot access files with multiple hard links.",
            ));
        }
        let mut buffer = vec![0u16; 32768];
        let length = unsafe { GetFinalPathNameByHandleW(handle, &mut buffer, FILE_NAME_NORMALIZED) }
            as usize;
        if length == 0 || length >= buffer.len() {
            return Err(io::Error::other(
                "Could not verify the opened workspace file path.",
            ));
        }
        let actual = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]));
        if !actual.starts_with(root) || !directory && actual == root {
            return Err(io::Error::other("Paths may not leave the workspace."));
        }
        Ok(())
    }

    pub(super) fn pin_parents(root: &Path, target: &Path) -> Result<Vec<fs::File>> {
        let relative = target
            .strip_prefix(root)
            .map_err(|_| "Paths may not leave the workspace.")?;
        let mut candidate = root.to_path_buf();
        let mut handles = vec![open(root, &candidate, true).map_err(message)?];
        for component in relative
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .components()
        {
            candidate.push(component);
            handles.push(open(root, &candidate, true).map_err(message)?);
        }
        Ok(handles)
    }
    pub(in crate::local_models) fn list_entries(
        root: &Path,
        hint: &str,
        limit: usize,
    ) -> Result<Vec<(std::ffi::OsString, bool)>> {
        let path = workspace_path(root, hint, false)?;
        let directory = open(root, &path, true).map_err(message)?;
        let handle = HANDLE(directory.as_raw_handle());
        let mut buffer = [0u64; 4096];
        let mut results = Vec::new();
        let name_offset = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
        let invalid = || "Windows returned invalid workspace directory entries.".to_owned();
        while results.len() < limit {
            // SAFETY: directory owns the verified handle and the output buffer is aligned and writable.
            let result = unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    FileFullDirectoryInfo,
                    buffer.as_mut_ptr().cast(),
                    size_of_val(&buffer) as u32,
                )
            };
            if let Err(error) = result {
                if error.code() == windows::core::HRESULT::from_win32(ERROR_NO_MORE_FILES.0) {
                    break;
                }
                return Err(error.to_string());
            }
            let mut offset = 0;
            loop {
                let remaining = size_of_val(&buffer) - offset;
                if remaining < std::mem::size_of::<FILE_FULL_DIR_INFO>() {
                    return Err(invalid());
                }
                // SAFETY: offset is aligned and a full, initialized header is inside the buffer.
                let entry = unsafe {
                    &*buffer
                        .as_ptr()
                        .byte_add(offset)
                        .cast::<FILE_FULL_DIR_INFO>()
                };
                let name_bytes = entry.FileNameLength as usize;
                let next = entry.NextEntryOffset as usize;
                let record_bytes = if next == 0 { remaining } else { next };
                if record_bytes > remaining
                    || record_bytes < name_offset
                    || name_bytes > record_bytes - name_offset
                    || !name_bytes.is_multiple_of(2)
                    || !next.is_multiple_of(std::mem::align_of::<FILE_FULL_DIR_INFO>())
                {
                    return Err(invalid());
                }
                if entry.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
                    // SAFETY: the validated UTF-16 name range is inside this initialized record.
                    let units = unsafe {
                        std::slice::from_raw_parts(
                            buffer.as_ptr().byte_add(offset + name_offset).cast::<u16>(),
                            name_bytes / 2,
                        )
                    };
                    if !matches!(units, [46] | [46, 46]) {
                        results.push((
                            std::ffi::OsString::from_wide(units),
                            entry.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                        ));
                    }
                }
                if next == 0 || results.len() == limit {
                    break;
                }
                offset += next;
            }
        }
        Ok(results)
    }
}

#[cfg(windows)]
pub(super) use windows_files::list_entries;

#[cfg(not(any(unix, windows)))]
pub(super) fn list_entries(root: &Path, hint: &str, limit: usize) -> Result<Vec<(std::ffi::OsString, bool)>> {
    let path = workspace_path(root, hint, false)?;
    Ok(fs::read_dir(path)
        .map_err(message)?
        .take(limit)
        .flatten()
        .map(|entry| {
            (
                entry.file_name(),
                entry.file_type().is_ok_and(|kind| kind.is_dir()),
            )
        })
        .collect())
}

#[cfg(unix)]
pub(in crate::local_models) use unix_files::open_text;

#[cfg(unix)]
pub(super) use unix_files::{list_entries, write_atomic};

#[cfg(unix)]
pub(super) mod unix_files {
    use crate::local_models::tools::*;
    use std::ffi::{CStr, CString, OsStr, OsString};
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    };

    pub(in crate::local_models::tools) fn open_at(dir: &fs::File, name: &CStr, flags: i32) -> std::io::Result<fs::File> {
        // The descriptor is exclusively owned on success. No component is followed.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        if fd < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(unsafe { fs::File::from_raw_fd(fd) })
        }
    }

    pub(in crate::local_models::tools) fn open_root(root: &Path) -> Result<fs::File> {
        if !root.is_absolute() {
            return Err("Choose an absolute workspace root.".into());
        }
        let flags = libc::O_RDONLY | libc::O_DIRECTORY;
        let mut dir = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open("/")
            .map_err(message)?;
        for component in root.components() {
            match component {
                Component::RootDir => (),
                Component::Normal(part) => {
                    let part =
                        CString::new(part.as_bytes()).map_err(|_| "Invalid workspace name.")?;
                    dir = open_at(&dir, &part, flags).map_err(message)?;
                }
                _ => return Err("Choose a canonical workspace root.".into()),
            }
        }
        Ok(dir)
    }

    fn parent(root: &Path, hint: &str) -> Result<(fs::File, CString)> {
        validate_path(hint)?;
        let mut parts = Path::new(hint).components().peekable();
        let mut dir = open_root(root)?;
        while let Some(component) = parts.next() {
            let part = match component {
                Component::CurDir => continue,
                Component::Normal(part) => part,
                _ => return Err("Paths may not leave the workspace.".into()),
            };
            let name = CString::new(part.as_bytes()).map_err(|_| "Invalid file name.")?;
            if parts.peek().is_none() {
                return Ok((dir, name));
            }
            dir = open_at(&dir, &name, libc::O_RDONLY | libc::O_DIRECTORY).map_err(message)?;
        }
        Err("Choose a file inside the workspace.".into())
    }

    pub(in crate::local_models) fn list_entries(
        root: &Path,
        hint: &str,
        limit: usize,
    ) -> Result<Vec<(OsString, bool)>> {
        let dir = if Path::new(hint).components().eq([Component::CurDir]) {
            open_root(root)?
        } else {
            let (parent, name) = parent(root, hint)?;
            open_at(&parent, &name, libc::O_RDONLY | libc::O_DIRECTORY).map_err(message)?
        };
        // fdopendir owns the descriptor on success. closedir releases it.
        let stream = unsafe { libc::fdopendir(dir.as_raw_fd()) };
        if stream.is_null() {
            return Err(message(std::io::Error::last_os_error()));
        }
        std::mem::forget(dir);
        let mut entries = Vec::new();
        while entries.len() < limit {
            let raw = unsafe { libc::readdir(stream) };
            if raw.is_null() {
                break;
            }
            // Each entry remains valid until the next readdir call.
            let entry = unsafe { &*raw };
            let name = unsafe { CStr::from_ptr(entry.d_name.as_ptr()) };
            if !matches!(name.to_bytes(), b"." | b"..") {
                entries.push((
                    OsStr::from_bytes(name.to_bytes()).to_owned(),
                    entry.d_type == libc::DT_DIR,
                ));
            }
        }
        unsafe { libc::closedir(stream) };
        Ok(entries)
    }

    fn checked(file: &fs::File) -> Result<fs::Metadata> {
        // File::metadata uses fstat on this descriptor, independent of path swaps.
        let metadata = file.metadata().map_err(message)?;
        if !metadata.is_file() {
            return Err("Choose a regular text file.".into());
        }
        if metadata.nlink() > 1 {
            return Err(
                "Permission denied: workspace tools cannot access files with multiple hard links."
                    .into(),
            );
        }
        Ok(metadata)
    }

    pub(in crate::local_models) fn open_text(root: &Path, hint: &str) -> Result<fs::File> {
        let (dir, name) = parent(root, hint)?;
        let file = open_at(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK).map_err(message)?;
        checked(&file)?;
        Ok(file)
    }

    fn destination(dir: &fs::File, name: &CStr) -> Result<Option<fs::Metadata>> {
        match open_at(dir, name, libc::O_RDONLY | libc::O_NONBLOCK) {
            Ok(file) => checked(&file).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(message(error)),
        }
    }

    pub(in crate::local_models) fn write_atomic(
        root: &Path,
        hint: &str,
        content: &str,
        expected: Option<&fs::Metadata>,
        require_absent: bool,
    ) -> Result<()> {
        if content.len() > EDIT_BYTES {
            return Err("Choose a file up to 2 MiB.".into());
        }
        let (dir, name) = parent(root, hint)?;
        let initial = destination(&dir, &name)?;
        let identity = |meta: &fs::Metadata| (meta.dev(), meta.ino());
        let version = |meta: &fs::Metadata| {
            (
                identity(meta),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec(),
            )
        };
        if (require_absent && initial.is_some())
            || expected.is_some_and(|before| Some(version(before)) != initial.as_ref().map(version))
        {
            return Err("The workspace file changed during the edit.".into());
        }
        let temporary =
            CString::new(format!(".pandacode-write-{}.tmp", uuid::Uuid::new_v4())).unwrap();
        let mut file = open_at(
            &dir,
            &temporary,
            libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY,
        )
        .map_err(message)?;
        let result = (|| {
            file.write_all(content.as_bytes()).map_err(message)?;
            if let Some(metadata) = &initial {
                file.set_permissions(metadata.permissions())
                    .map_err(message)?;
            }
            file.sync_all().map_err(message)?;
            let (current_dir, _) = parent(root, hint)?;
            if identity(&current_dir.metadata().map_err(message)?)
                != identity(&dir.metadata().map_err(message)?)
                || initial.as_ref().map(version) != destination(&dir, &name)?.as_ref().map(version)
            {
                return Err("The workspace path changed during the edit.".into());
            }
            // renameat replaces only the directory entry, never the target of a link.
            let fd = dir.as_raw_fd();
            if unsafe { libc::renameat(fd, temporary.as_ptr(), fd, name.as_ptr()) } != 0 {
                return Err(message(std::io::Error::last_os_error()));
            }
            Ok(())
        })();
        if result.is_err() {
            unsafe { libc::unlinkat(dir.as_raw_fd(), temporary.as_ptr(), 0) };
        }
        result
    }
}
