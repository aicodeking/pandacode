//! Handle-bound removal inside a pinned checkout: unlinking workspace files, creating
//! and clearing child directories, and binding child validation to `git` processes.
use super::*;

impl CheckoutDir {
    pub(crate) fn unlink_workspace_file(&self, relative: &Path) -> Result<()> {
        use std::path::Component;
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return Err(CHECKOUT_CHANGED.into());
        }
        #[cfg(unix)]
        {
            use std::{os::fd::AsRawFd, os::unix::ffi::OsStrExt};
            let mut parent = self.fd.try_clone().map_err(|e| e.to_string())?;
            let mut parts = relative
                .components()
                .filter_map(|part| match part {
                    Component::Normal(name) => Some(name),
                    _ => None,
                })
                .peekable();
            while let Some(part) = parts.next() {
                let name = std::ffi::CString::new(part.as_bytes()).map_err(|e| e.to_string())?;
                if parts.peek().is_some() {
                    parent = crate::tool_images::open_directory_at(
                        parent.as_raw_fd(),
                        &name,
                        crate::tool_images::mount_policy(),
                    )
                    .map_err(|e| e.to_string())?;
                } else if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            self.pin.unlink_relative(relative)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = relative;
            Err("Handle-bound deletion is unavailable on this platform.".into())
        }
    }
}

impl CheckoutDir {
    pub(crate) fn create_child(&self, name: &std::ffi::OsStr) -> Result<CheckoutDir> {
        if Path::new(name).components().count() != 1
            || !matches!(
                Path::new(name).components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return Err(CHECKOUT_CHANGED.into());
        }
        #[cfg(unix)]
        {
            use std::{os::fd::AsRawFd, os::unix::ffi::OsStrExt};
            let name = std::ffi::CString::new(name.as_bytes()).map_err(|e| e.to_string())?;
            if unsafe { libc::mkdirat(self.fd.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
        }
        #[cfg(not(unix))]
        std::fs::create_dir(self.canonical.join(name)).map_err(|e| e.to_string())?;
        self.open_child(name)
    }

    pub(crate) fn open_child(&self, name: &std::ffi::OsStr) -> Result<CheckoutDir> {
        if Path::new(name).components().count() != 1
            || !matches!(
                Path::new(name).components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return Err(CHECKOUT_CHANGED.into());
        }
        #[cfg(unix)]
        {
            use std::{
                os::fd::AsRawFd,
                os::unix::{ffi::OsStrExt, fs::MetadataExt},
            };
            let part = std::ffi::CString::new(name.as_bytes()).map_err(|e| e.to_string())?;
            let fd = crate::tool_images::open_directory_at(
                self.fd.as_raw_fd(),
                &part,
                crate::tool_images::mount_policy(),
            )
            .map_err(|e| e.to_string())?;
            let stat = std::fs::File::from(fd.try_clone().map_err(|e| e.to_string())?)
                .metadata()
                .map_err(|e| e.to_string())?;
            Ok(CheckoutDir {
                canonical: self.canonical.join(name),
                fd,
                identity: (stat.dev(), stat.ino()),
            })
        }
        #[cfg(windows)]
        {
            let pin = self.pin.open_child(&self.canonical.join(name))?;
            Ok(CheckoutDir {
                canonical: pin.canonical.clone(),
                pin,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            open_checkout_dir(&self.canonical.join(name))
        }
    }

    pub(crate) fn verify_child(&self, child: &CheckoutDir) -> Result<()> {
        let live = open_checkout_dir(&self.canonical).map_err(|_| CHECKOUT_CHANGED)?;
        let name = child.canonical.file_name().ok_or(CHECKOUT_CHANGED)?;
        if !live.identity().same_directory(&self.identity())
            || child.canonical.parent() != Some(self.canonical.as_path())
            || !self
                .open_child(name)?
                .identity()
                .same_directory(&child.identity())
        {
            return Err(CHECKOUT_CHANGED.into());
        }
        Ok(())
    }

    pub(crate) fn remove_child_tree(&self, child: &CheckoutDir) -> Result<()> {
        self.verify_child(child)?;
        #[cfg(unix)]
        {
            use std::{os::fd::AsRawFd, os::unix::ffi::OsStrExt};
            clear_unix_directory(child.fd.as_raw_fd(), 0)?;
            self.verify_child(child)?;
            let name = std::ffi::CString::new(
                child
                    .canonical
                    .file_name()
                    .ok_or(CHECKOUT_CHANGED)?
                    .as_bytes(),
            )
            .map_err(|e| e.to_string())?;
            if unsafe { libc::unlinkat(self.fd.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) }
                != 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            child.pin.remove_contents_and_self()
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err("Handle-bound deletion is unavailable on this platform.".into())
        }
    }
}

#[cfg(unix)]
pub(super) fn clear_unix_directory(fd: libc::c_int, depth: usize) -> Result<()> {
    use std::os::fd::AsRawFd;
    if depth > 256 {
        return Err("Worktree directory nesting exceeds 256 levels.".into());
    }
    let raw = unsafe {
        libc::openat(
            fd,
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let stream = unsafe { libc::fdopendir(raw) };
    if stream.is_null() {
        unsafe { libc::close(raw) };
        return Err(std::io::Error::last_os_error().to_string());
    }
    struct Stream(*mut libc::DIR);
    impl Drop for Stream {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let stream = Stream(stream);
    loop {
        #[cfg(target_os = "macos")]
        let errno = unsafe { libc::__error() };
        #[cfg(target_os = "linux")]
        let errno = unsafe { libc::__errno_location() };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        unsafe {
            *errno = 0;
        }
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if unsafe { *errno } != 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe {
            libc::fstatat(
                fd,
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let stat = unsafe { stat.assume_init() };
        let directory = stat.st_mode & libc::S_IFMT == libc::S_IFDIR;
        if directory {
            let child =
                crate::tool_images::open_directory_at(fd, name, crate::tool_images::mount_policy())
                    .map_err(|e| e.to_string())?;
            let mut opened = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe { libc::fstat(child.as_raw_fd(), opened.as_mut_ptr()) } != 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let opened = unsafe { opened.assume_init() };
            if (opened.st_dev, opened.st_ino) != (stat.st_dev, stat.st_ino) {
                return Err(CHECKOUT_CHANGED.into());
            }
            clear_unix_directory(child.as_raw_fd(), depth + 1)?;
            #[allow(clippy::unnecessary_cast)]
            let identity = (opened.st_dev as u64, opened.st_ino as u64);
            if unix_dir_identity_at(fd, name) != Some(identity) {
                return Err(CHECKOUT_CHANGED.into());
            }
        }
        if unsafe {
            libc::unlinkat(
                fd,
                name.as_ptr(),
                if directory { libc::AT_REMOVEDIR } else { 0 },
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    Ok(())
}

impl CheckoutDir {
    pub(crate) fn bind_child_validation(
        &self,
        child: &CheckoutDir,
        command: &mut std::process::Command,
    ) -> Result<()> {
        self.verify_child(child)?;
        #[cfg(unix)]
        {
            use std::{
                ffi::CString,
                os::{
                    fd::AsRawFd,
                    unix::{ffi::OsStrExt, process::CommandExt},
                },
            };
            let parent = CString::new(self.canonical.as_os_str().as_bytes())
                .map_err(|_| CHECKOUT_CHANGED)?;
            let name = CString::new(
                child
                    .canonical
                    .file_name()
                    .ok_or(CHECKOUT_CHANGED)?
                    .as_bytes(),
            )
            .map_err(|_| CHECKOUT_CHANGED)?;
            let parent_fd = self.fd.as_raw_fd();
            let parent_identity = self.identity;
            let child_identity = child.identity;
            #[cfg(target_os = "linux")]
            let child_fd = child.fd.as_raw_fd();
            // SAFETY: both pins outlive spawn; no allocation or locks in the child.
            unsafe {
                command.pre_exec(move || {
                    if unix_dir_identity_at(libc::AT_FDCWD, &parent) != Some(parent_identity)
                        || unix_dir_identity_at(parent_fd, &name) != Some(child_identity)
                    {
                        return Err(std::io::Error::from_raw_os_error(libc::ESTALE));
                    }
                    #[cfg(target_os = "linux")]
                    if libc::fcntl(child_fd, libc::F_SETFD, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(not(unix))]
        let _ = command;
        Ok(())
    }
}
