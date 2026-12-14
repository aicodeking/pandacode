use super::*;

pub(super) struct StagingDir {
    pub(super) path: PathBuf,
    #[cfg(unix)]
    pub(super) handle: std::fs::File,
}

impl StagingDir {
    pub(super) fn open(path: &Path) -> Result<Self> {
        #[cfg(unix)]
        let handle = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(path)
                .map_err(io_error)?
        };
        #[cfg(not(unix))]
        if !path.symlink_metadata().map_err(io_error)?.is_dir() {
            return Err("The model cache is not a directory.".into());
        }
        Ok(Self {
            path: path.to_owned(),
            #[cfg(unix)]
            handle,
        })
    }

    pub(super) fn child(&self, name: &str, allow_existing: bool) -> Result<Self> {
        let path = self.path.join(name);
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = stage_name(name)?;
            let fd = self.handle.as_raw_fd();
            // SAFETY: fd remains open and this is a NUL-terminated single filename.
            if unsafe { libc::mkdirat(fd, name.as_ptr(), 0o700) } != 0 {
                let error = std::io::Error::last_os_error();
                if !allow_existing || error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(io_error(error));
                }
            }
            let child = unsafe {
                libc::openat(
                    fd,
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if child < 0 {
                return Err(io_error(std::io::Error::last_os_error()));
            }
            Ok(Self {
                path,
                handle: unsafe { std::fs::File::from_raw_fd(child) },
            })
        }
        #[cfg(not(unix))]
        {
            match std::fs::create_dir(&path) {
                Ok(()) => {}
                Err(error)
                    if allow_existing && error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
            Self::open(&path)
        }
    }

    pub(super) fn file(&self, name: &str, write: bool, resume: bool) -> std::io::Result<tokio::fs::File> {
        self.std_file(name, write, resume)
            .map(tokio::fs::File::from_std)
    }

    pub(super) fn std_file(&self, name: &str, write: bool, resume: bool) -> std::io::Result<std::fs::File> {
        #[cfg(unix)]
        let file = {
            use std::os::fd::{AsRawFd, FromRawFd};
            use std::os::unix::fs::MetadataExt;
            let access = match (write, resume) {
                (false, _) => libc::O_RDONLY,
                (true, true) => libc::O_RDWR | libc::O_APPEND,
                (true, false) => libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            };
            let name = stage_name(name).map_err(std::io::Error::other)?;
            // SAFETY: the directory stays open, name is NUL-terminated, and fd is owned on success.
            let fd = unsafe {
                libc::openat(
                    self.handle.as_raw_fd(),
                    name.as_ptr(),
                    access | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let file = unsafe { std::fs::File::from_raw_fd(fd) };
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.nlink() != 1 {
                return Err(std::io::Error::other(
                    "A model staging file must be regular and have exactly one hard link.",
                ));
            }
            file
        };
        #[cfg(not(unix))]
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(write)
            .append(write && resume)
            .create_new(write && !resume)
            .open(self.path.join(name))?;
        Ok(file)
    }

    pub(super) fn existing(&self, name: &str) -> Result<Option<tokio::fs::File>> {
        match self.file(name, false, false) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(error)),
        }
    }

    pub(super) fn unlink(&self, name: &str) -> Result<()> {
        #[cfg(unix)]
        let result = {
            use std::os::fd::AsRawFd;
            let name = stage_name(name)?;
            // SAFETY: the directory stays open and name is a single NUL-terminated entry.
            if unsafe { libc::unlinkat(self.handle.as_raw_fd(), name.as_ptr(), 0) } == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        };
        #[cfg(not(unix))]
        let result = std::fs::remove_file(self.path.join(name));
        match result {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(error)),
        }
    }

    pub(super) fn rename(&self, name: &str, destination: &Self, target: &str) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = stage_name(name)?;
            let target = stage_name(target)?;
            // SAFETY: both directories stay open and both filenames are NUL-terminated.
            if unsafe {
                libc::renameat(
                    self.handle.as_raw_fd(),
                    name.as_ptr(),
                    destination.handle.as_raw_fd(),
                    target.as_ptr(),
                )
            } != 0
            {
                return Err(io_error(std::io::Error::last_os_error()));
            }
            Ok(())
        }
        #[cfg(not(unix))]
        std::fs::rename(self.path.join(name), destination.path.join(target)).map_err(io_error)
    }

    pub(super) fn remove_empty(&self, name: &str) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = stage_name(name)?;
            // SAFETY: the directory handle and the NUL-terminated name remain live.
            if unsafe { libc::unlinkat(self.handle.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) }
                != 0
            {
                return Err(io_error(std::io::Error::last_os_error()));
            }
            Ok(())
        }
        #[cfg(not(unix))]
        std::fs::remove_dir(self.path.join(name)).map_err(io_error)
    }

    pub(super) fn still_at_path(&self) -> Result<bool> {
        let current = Self::open(&self.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let a = self.handle.metadata().map_err(io_error)?;
            let b = current.handle.metadata().map_err(io_error)?;
            Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
        }
        #[cfg(not(unix))]
        Ok(current.path == self.path)
    }
}

#[cfg(unix)]
pub(super) fn stage_name(name: &str) -> Result<std::ffi::CString> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains('/') {
        return Err("Invalid model cache filename.".into());
    }
    std::ffi::CString::new(name).map_err(|_| "Invalid model cache filename.".into())
}

#[cfg(test)]
pub(in crate::local_models) async fn resumable_offset(path: &Path, size: u64, hash: Option<&str>) -> Result<u64> {
    let dir = StagingDir::open(path.parent().ok_or("Invalid model cache path.")?)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid model cache path.")?;
    resume_in(&dir, name, size, hash).await
}

pub(super) async fn resume_in(dir: &StagingDir, name: &str, size: u64, hash: Option<&str>) -> Result<u64> {
    let Some(mut file) = dir.existing(name)? else {
        return Ok(0);
    };
    let Some(hash) = hash else { return Ok(0) };
    let length = file.metadata().await.map_err(io_error)?.len();
    if length > size || length == size && length > 0 && !verify_open_hash(&mut file, hash).await? {
        return Ok(0);
    }
    Ok(length)
}

#[cfg(test)]
pub(in crate::local_models) async fn verify_hash(path: &Path, expected: &str) -> Result<bool> {
    let dir = StagingDir::open(path.parent().ok_or("Invalid model cache path.")?)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid model cache path.")?;
    let mut input = dir.file(name, false, false).map_err(io_error)?;
    verify_open_hash(&mut input, expected).await
}

pub(super) async fn verify_open_hash(input: &mut tokio::fs::File, expected: &str) -> Result<bool> {
    Ok(open_hash(input).await?.eq_ignore_ascii_case(expected))
}

pub(super) async fn open_hash(input: &mut tokio::fs::File) -> Result<String> {
    input
        .seek(std::io::SeekFrom::Start(0))
        .await
        .map_err(io_error)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = input.read(&mut buffer).await.map_err(io_error)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(in crate::local_models) async fn cleanup_mlx(
    root: &Path,
    path: &Path,
    result: Option<Result<()>>,
) -> Option<Result<()>> {
    match remove_dir(root, path).await {
        Ok(()) => result,
        Err(cleanup) => Some(Err(match result {
            Some(Err(error)) => {
                format!("{error} Could not clean up the partial download: {cleanup}")
            }
            _ => format!("Could not clean up the partial download: {cleanup}"),
        })),
    }
}

pub(super) async fn remove_dir(root: &Path, path: &Path) -> Result<()> {
    let unsafe_path = || "Invalid managed MLX cleanup path.".to_owned();
    let relative = path.strip_prefix(root).map_err(|_| unsafe_path())?;
    let names = relative
        .components()
        .map(|component| match component {
            std::path::Component::Normal(name) => Ok(name.to_owned()),
            _ => Err(unsafe_path()),
        })
        .collect::<Result<Vec<_>>>()?;
    if names.is_empty() || root.file_name().is_none_or(|name| name != "mlx-models") {
        return Err(unsafe_path());
    }
    let root = root.to_owned();
    crate::blocking(move || match safe_remove::remove(&root, &names) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    })
    .await
}

#[cfg(unix)]
pub(super) mod safe_remove {
    use std::{
        ffi::{CStr, CString, OsString},
        fs::File,
        io,
        os::{
            fd::{AsRawFd, FromRawFd, RawFd},
            unix::{ffi::OsStrExt, fs::OpenOptionsExt},
        },
        path::Path,
    };

    pub(in crate::local_models::installer) fn remove(root: &Path, names: &[OsString]) -> io::Result<()> {
        let root = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)?;
        let (last, parents) = names.split_last().expect("nonempty cleanup path");
        let mut parent = root;
        for name in parents {
            parent = open_dir(parent.as_raw_fd(), &CString::new(name.as_bytes())?)?;
        }
        remove_entry(parent.as_raw_fd(), &CString::new(last.as_bytes())?, 0)
    }

    fn open_dir(parent: RawFd, name: &CStr) -> io::Result<File> {
        // SAFETY: caller keeps the parent open and supplies a NUL-terminated single name.
        let fd = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a new owned file descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    struct Entries(*mut libc::DIR);

    impl Drop for Entries {
        fn drop(&mut self) {
            // SAFETY: this stream owns its duplicated file descriptor.
            unsafe { libc::closedir(self.0) };
        }
    }

    fn remove_entry(parent: RawFd, name: &CStr, depth: usize) -> io::Result<()> {
        if depth > 128 {
            return Err(io::Error::other(
                "The MLX cache directory is too deeply nested.",
            ));
        }
        let flags = match open_dir(parent, name) {
            Ok(directory) => {
                let fd = directory.as_raw_fd();
                // SAFETY: F_DUPFD_CLOEXEC returns a fresh descriptor; fdopendir takes it on success.
                let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
                if duplicate < 0 {
                    return Err(io::Error::last_os_error());
                }
                let stream = unsafe { libc::fdopendir(duplicate) };
                if stream.is_null() {
                    let error = io::Error::last_os_error();
                    unsafe { libc::close(duplicate) };
                    return Err(error);
                }
                let entries = Entries(stream);
                loop {
                    // SAFETY: the live stream is used on this thread only and d_name lasts until next read.
                    let entry = unsafe { libc::readdir(entries.0) };
                    if entry.is_null() {
                        break;
                    }
                    let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
                    if !matches!(name.to_bytes(), b"." | b"..") {
                        match remove_entry(fd, name, depth + 1) {
                            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                                return Err(error)
                            }
                            _ => {}
                        }
                    }
                }
                libc::AT_REMOVEDIR
            }
            Err(error) if matches!(error.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => 0,
            Err(error) => return Err(error),
        };
        // SAFETY: unlinkat resolves only the final name relative to the live parent and never follows it.
        if unsafe { libc::unlinkat(parent, name.as_ptr(), flags) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
pub(super) mod safe_remove {
    use std::{
        ffi::OsString,
        fs::{self, File},
        io,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    fn pin(path: &Path) -> io::Result<File> {
        let file = File::options()
            .read(true)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(io::Error::other(
                "The MLX cache path contains a reparse point.",
            ));
        }
        Ok(file)
    }

    pub(in crate::local_models::installer) fn remove(root: &Path, names: &[OsString]) -> io::Result<()> {
        let (last, parents) = names.split_last().expect("nonempty cleanup path");
        let mut path = root.to_owned();
        let mut handles = vec![pin(&path)?];
        for name in parents {
            path.push(name);
            handles.push(pin(&path)?);
        }
        remove_entry(&path.join(last), 0)
    }

    fn remove_entry(path: &Path, depth: usize) -> io::Result<()> {
        if depth > 128 {
            return Err(io::Error::other(
                "The MLX cache directory is too deeply nested.",
            ));
        }
        let attributes = fs::symlink_metadata(path)?.file_attributes();
        if attributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
            return fs::remove_file(path);
        }
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
            let _directory = pin(path)?;
            for entry in fs::read_dir(path)? {
                match remove_entry(&entry?.path(), depth + 1) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
        }
        fs::remove_dir(path)
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) mod safe_remove {
    pub(in crate::local_models::installer) fn remove(_: &std::path::Path, _: &[std::ffi::OsString]) -> std::io::Result<()> {
        Err(std::io::Error::other(
            "Safe MLX cache removal is unavailable on this platform.",
        ))
    }
}
