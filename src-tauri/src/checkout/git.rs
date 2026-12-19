//! The Git binding of a pinned checkout: Git pointer files, worktree and common
//! directories, HEAD reads, and binding `git` child processes to the pinned directories.
use super::*;

/// Normalize Git's local pointer spelling without resolving symlinks or probing the disk.
pub(super) fn git_pointer_path(base: &Path, path: &[u8]) -> Option<PathBuf> {
    use std::path::Component;
    let path = path.trim_ascii_end();
    if path.is_empty()
        || path.contains(&0)
        || path.contains(&b'\n')
        || path.contains(&b'\r')
        || path
            .get(..2)
            .is_some_and(|prefix| prefix.iter().all(|byte| matches!(byte, b'/' | b'\\')))
    {
        return None;
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(path)
    };
    #[cfg(not(unix))]
    let path = std::str::from_utf8(path).ok()?;
    let path = Path::new(path);
    if !path.is_absolute() && path.has_root() {
        return None;
    }
    #[cfg(windows)]
    if matches!(path.components().next(), Some(Component::Prefix(_))) && !path.is_absolute() {
        return None;
    }
    let absolute = path.is_absolute();
    let mut normalized = if absolute {
        PathBuf::new()
    } else {
        base.to_owned()
    };
    let mut descended = false;
    for component in path.components() {
        match component {
            Component::ParentDir if absolute || descended || !normalized.pop() => return None,
            Component::ParentDir | Component::CurDir => {}
            _ => {
                descended = true;
                normalized.push(component);
            }
        }
    }
    Some(normalized)
}

pub(crate) fn local_git_path(path: &Path) -> bool {
    #[cfg(test)]
    if crate::tool_images::remote_mounts_simulated() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        !path.as_os_str().as_bytes().starts_with(b"//") && !crate::tool_images::is_autofs_path(path)
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let (Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) = prefix.kind() else {
            return false;
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root_path: *const u16) -> u32;
        }
        const DRIVE_REMOTE: u32 = 4;
        let disk = [u16::from(disk), u16::from(b':'), u16::from(b'\\'), 0];
        let drive_type = unsafe { GetDriveTypeW(disk.as_ptr()) };
        matches!(drive_type, 2..=6) && drive_type != DRIVE_REMOTE
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.is_absolute()
    }
}

/// The share a network spelling names (`\\server\share`, a mapped drive, `//host`,
/// `/net/host`), compared case-insensitively; `None` for an ordinary local spelling.
pub(super) fn network_root(path: &Path) -> Option<String> {
    if local_git_path(path) {
        return None;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return None;
        };
        let root = match prefix.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                format!(
                    "unc:{}\\{}",
                    server.to_string_lossy(),
                    share.to_string_lossy()
                )
            }
            Prefix::Disk(disk) | Prefix::VerbatimDisk(disk) => format!("disk:{}", disk as char),
            _ => return None,
        };
        Some(root.to_lowercase())
    }
    #[cfg(not(windows))]
    {
        let root: PathBuf = path.components().take(3).collect();
        Some(root.to_string_lossy().to_lowercase())
    }
}

/// Git metadata must be local for Design; under [`with_any_mount`] it may also live on the
/// checkout's own network share, but a repository's pointer can never reach another share.
pub(crate) fn git_path_allowed(path: &Path, checkout: &Path) -> bool {
    local_git_path(path)
        || (any_mount()
            && network_root(path).is_some_and(|root| Some(root) == network_root(checkout)))
}

pub(super) fn open_git_dir(path: &Path, checkout: &Path) -> Option<CheckoutDir> {
    git_path_allowed(path, checkout)
        .then(|| open_checkout_dir(path).ok())
        .flatten()
}

pub(crate) struct GitCheckout {
    pub(crate) dir: CheckoutDir,
    common: Option<CheckoutDir>,
    linked: bool,
    _pointer: Option<std::fs::File>,
}

impl GitCheckout {
    pub(crate) fn common(&self) -> &CheckoutDir {
        self.common.as_ref().unwrap_or(&self.dir)
    }

    /// Bind Git to the opened worktree and explicitly select the verified
    /// metadata directories. Git must never rediscover a repo via a gitfile
    /// or by walking up through the checkout's parents.
    pub(crate) fn bind_command(
        &self,
        checkout: &CheckoutDir,
        root: &Path,
        command: &mut std::process::Command,
        args: &[&str],
    ) -> Result<()> {
        self.verify_binding(checkout, root)?;
        let standard = self._pointer.is_none() && self.common.is_none();
        command.env("GIT_WORK_TREE", ".");
        if standard {
            // The child's working directory is the open checkout. Git resolves
            // this relative path even if an ancestor was renamed after spawn.
            command.env("GIT_DIR", ".git").env_remove("GIT_COMMON_DIR");
        }
        #[cfg(unix)]
        self.bind_unix_command(checkout, command, standard, args)?;
        #[cfg(not(unix))]
        {
            let _ = args;
            #[cfg(windows)]
            let simplify = dunce::simplified;
            #[cfg(not(windows))]
            let simplify = |path: &Path| path;
            command.current_dir(simplify(checkout.canonical_path()));
            if !standard {
                command
                    .env("GIT_DIR", simplify(self.dir.canonical_path()))
                    .env("GIT_COMMON_DIR", simplify(self.common().canonical_path()));
            }
        }
        Ok(())
    }

    pub(crate) fn verify_binding(&self, checkout: &CheckoutDir, root: &Path) -> Result<()> {
        let live = open_checkout_dir(root).map_err(|_| CHECKOUT_CHANGED)?;
        let git = resolve_git_checkout(&live).ok_or(CHECKOUT_CHANGED)?;
        if !live.identity().same_directory(&checkout.identity())
            || live.canonical != checkout.canonical
            || !git.dir.identity().same_directory(&self.dir.identity())
            || !git
                .common()
                .identity()
                .same_directory(&self.common().identity())
        {
            return Err(CHECKOUT_CHANGED.into());
        }
        Ok(())
    }

    #[cfg(unix)]
    fn bind_unix_command(
        &self,
        checkout: &CheckoutDir,
        command: &mut std::process::Command,
        standard: bool,
        args: &[&str],
    ) -> Result<()> {
        use std::{os::fd::AsRawFd, os::unix::process::CommandExt};

        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let fd = checkout.fd.as_raw_fd();
        let metadata = [&self.dir, self.common()];
        let metadata_fds = metadata.map(|dir| dir.fd.as_raw_fd());
        let root = CString::new(checkout.canonical.as_os_str().as_bytes())
            .map_err(|_| CHECKOUT_CHANGED)?;
        let checkout_identity = checkout.identity;
        let paths = metadata.map(|dir| relative_metadata_path(&checkout.canonical, &dir.canonical));
        let locations = paths
            .each_ref()
            .map(|path| CString::new(path.as_os_str().as_bytes()));
        let [directory, common] = locations;
        let locations = [
            (
                directory.map_err(|_| CHECKOUT_CHANGED)?,
                metadata_fds[0],
                metadata[0].identity,
            ),
            (
                common.map_err(|_| CHECKOUT_CHANGED)?,
                metadata_fds[1],
                metadata[1].identity,
            ),
        ];
        #[cfg(target_os = "linux")]
        {
            let _ = (standard, args);
            command.env("GIT_DIR", format!("/proc/self/fd/{}", metadata_fds[0]));
            if self.common.is_some() {
                command.env(
                    "GIT_COMMON_DIR",
                    format!("/proc/self/fd/{}", metadata_fds[1]),
                );
            } else {
                command.env_remove("GIT_COMMON_DIR");
            }
        }
        #[cfg(not(target_os = "linux"))]
        let metadata_only = {
            let mut args = args;
            while let ["-c", _, rest @ ..] = args {
                args = rest;
            }
            matches!(
                args.first(),
                Some(
                    &("symbolic-ref"
                        | "rev-parse"
                        | "branch"
                        | "show-ref"
                        | "for-each-ref"
                        | "check-ref-format"
                        | "config"
                        | "rev-list"
                        | "merge-base"
                        | "cat-file"
                        | "ls-tree"
                        | "diff-tree"
                        | "log"
                        | "show")
                )
            ) || args.starts_with(&["worktree", "prune"])
                || args.starts_with(&["worktree", "list"])
        };
        #[cfg(not(target_os = "linux"))]
        {
            let _ = standard;
            if metadata_only {
                command.env("GIT_DIR", ".").env(
                    "GIT_WORK_TREE",
                    relative_metadata_path(&self.dir.canonical, &checkout.canonical),
                );
                if self.common.is_some() {
                    command.env(
                        "GIT_COMMON_DIR",
                        relative_metadata_path(&self.dir.canonical, &self.common().canonical),
                    );
                } else {
                    command.env_remove("GIT_COMMON_DIR");
                }
            } else {
                command.env("GIT_DIR", &paths[0]);
                if self.common.is_some() {
                    command.env("GIT_COMMON_DIR", &paths[1]);
                } else {
                    command.env_remove("GIT_COMMON_DIR");
                }
            }
        }
        // SAFETY: pins live through spawn; the child uses only libc and pre-built values.
        unsafe {
            command.pre_exec(move || {
                if unix_dir_identity_at(libc::AT_FDCWD, &root) != Some(checkout_identity)
                    || libc::fchdir(fd) != 0
                {
                    return Err(std::io::Error::from_raw_os_error(libc::ESTALE));
                }
                for (path, pin, identity) in &locations {
                    if unix_dir_identity_at(libc::AT_FDCWD, path) != Some(*identity) {
                        return Err(std::io::Error::from_raw_os_error(libc::ESTALE));
                    }
                    #[cfg(target_os = "macos")]
                    if !macos_git_metadata_is_named(*pin, *identity) {
                        return Err(std::io::Error::from_raw_os_error(libc::ESTALE));
                    }
                    #[cfg(target_os = "linux")]
                    if libc::fcntl(*pin, libc::F_SETFD, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                #[cfg(not(target_os = "linux"))]
                if metadata_only && libc::fchdir(metadata_fds[0]) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }
}

#[cfg(unix)]
pub(crate) fn relative_metadata_path(checkout: &Path, target: &Path) -> PathBuf {
    let common = checkout
        .ancestors()
        .find(|ancestor| target.starts_with(ancestor));
    let Some(common) = common else {
        return target.to_owned();
    };
    let parents = checkout
        .strip_prefix(common)
        .expect("common ancestor")
        .components();
    let mut path = PathBuf::from(".");
    for _ in parents {
        path.push("..");
    }
    path.join(target.strip_prefix(common).expect("common ancestor"))
}

#[cfg(target_os = "macos")]
pub(super) fn macos_git_metadata_is_named(fd: libc::c_int, identity: (u64, u64)) -> bool {
    let mut path = [0; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(fd, libc::F_GETPATH, path.as_mut_ptr()) } != 0 {
        return false;
    }
    let path = unsafe { std::ffi::CStr::from_ptr(path.as_ptr()) };
    unix_dir_identity_at(libc::AT_FDCWD, path) == Some(identity)
}

#[cfg(unix)]
pub(super) fn unix_dir_identity_at(fd: libc::c_int, path: &std::ffi::CStr) -> Option<(u64, u64)> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            fd,
            path.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    // `dev_t` and `ino_t` widths differ across Unix targets.
    #[allow(clippy::unnecessary_cast)]
    (stat.st_mode & libc::S_IFMT == libc::S_IFDIR)
        .then_some((stat.st_dev as u64, stat.st_ino as u64))
}

/// Resolve ordinary repositories, gitfiles from --separate-git-dir, and
/// registered linked worktrees with the same no-follow directory opens.
pub(crate) fn resolve_git_checkout(checkout: &CheckoutDir) -> Option<GitCheckout> {
    let base = checkout.canonical.as_path();
    if let Some(dir) = open_git_dir(&base.join(".git"), base) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if unix_dir_identity_at(checkout.fd.as_raw_fd(), c".git") != Some(dir.identity) {
                return None;
            }
        }
        let common = common_git_pointer(&dir, base)?;
        return Some(GitCheckout {
            dir,
            common,
            linked: false,
            _pointer: None,
        });
    }
    let root = checkout.canonical.as_path();
    #[cfg(windows)]
    let root = dunce::simplified(root);
    let dot_git = checkout.open_git_file(".git")?;
    let key = |file: &std::fs::File| FileKey::of(file, &file.metadata().ok()?).ok().flatten();
    let before = key(&dot_git)?;
    let pointer = read_git_bytes(&dot_git)?;
    let target = git_pointer_path(root, pointer.strip_prefix(b"gitdir: ")?)?;
    let dir = open_git_dir(&target, base)?;
    let common = common_git_pointer(&dir, base)?;
    if let Some(common) = &common {
        let worktrees = open_git_dir(&common.canonical.join("worktrees"), base)?;
        let expected = open_git_dir(&worktrees.canonical.join(target.file_name()?), base)?;
        if !dir.identity().same_directory(&expected.identity())
            || git_pointer_path(&target, &dir.read_git_file("gitdir")?)? != root.join(".git")
        {
            return None;
        }
    } else {
        // A standalone gitfile must point to an actual administrative directory.
        // A broken linked worktree must never be mistaken for a standalone one.
        if !dir.git_entry_missing("gitdir") {
            return None;
        }
        open_git_dir(&dir.canonical.join("objects"), base)?;
        open_git_dir(&dir.canonical.join("refs"), base)
            .or_else(|| open_git_dir(&dir.canonical.join("reftable"), base))?;
    }
    let current = checkout.open_git_file(".git")?;
    if key(&current)? != before || read_git_bytes(&current)? != pointer {
        return None;
    }
    Some(GitCheckout {
        dir,
        linked: common.is_some(),
        common,
        _pointer: Some(dot_git),
    })
}

/// A missing common pointer means that Git keeps all metadata in `git`.
pub(super) fn common_git_pointer(git: &CheckoutDir, checkout: &Path) -> Option<Option<CheckoutDir>> {
    let path = git.canonical.as_path();
    #[cfg(windows)]
    let path = dunce::simplified(path);
    match git.read_git_file("commondir") {
        Some(pointer) => open_git_dir(&git_pointer_path(path, &pointer)?, checkout).map(Some),
        None if git.git_entry_missing("commondir") => Some(None),
        None => None,
    }
}

pub(super) fn worktree_head(checkout: &CheckoutDir) -> Option<(GitCheckout, Vec<u8>)> {
    let registration = resolve_git_checkout(checkout).filter(|git| git.linked)?;
    let head = read_git_head(&registration.dir)?;
    Some((registration, head))
}

/// Hold the verified administrative directories open while the caller acts on the worktree.
pub(crate) fn with_project_worktree<T>(
    project: &Path,
    worktree: &Path,
    action: impl FnOnce(&CheckoutDir, &str) -> Result<T>,
) -> Result<T> {
    in_checkout(project, |locked_project| {
        in_checkout(worktree, |locked_worktree| {
            let project = reopen_locked_checkout(project, &checkout_key(locked_project))?;
            let checkout = reopen_locked_checkout(worktree, &checkout_key(locked_worktree))?;
            let (registration, head) = worktree_head(&checkout).ok_or(CHECKOUT_CHANGED)?;
            let project_git = resolve_git_checkout(&project).ok_or(CHECKOUT_CHANGED)?;
            let common = project_git.common();
            if !registration
                .common()
                .identity()
                .same_directory(&common.identity())
            {
                return Err(CHECKOUT_CHANGED.into());
            }
            let token = checkout.token_for_head(Some(&head), Some(&registration));
            action(common, &token)
        })
    })
}

pub(super) fn read_git_head(git_dir: &CheckoutDir) -> Option<Vec<u8>> {
    let head = git_dir.read_git_file("HEAD")?;
    let value = head.trim_ascii_end();
    // Use the symbolic ref itself, so commits on that branch keep the same token.
    (value.starts_with(b"ref: refs/")
        || (matches!(value.len(), 40 | 64) && value.iter().all(u8::is_ascii_hexdigit)))
    .then_some(head)
}

impl CheckoutDir {
    pub(crate) fn verified_worktree_token(&self, project: &Path) -> Option<String> {
        let (registration, head) = worktree_head(self)?;
        let project_git = resolve_git_checkout(&open_checkout_dir(project).ok()?)?;
        registration
            .common()
            .identity()
            .same_directory(&project_git.common().identity())
            .then(|| self.token_for_head(Some(&head), Some(&registration)))
    }

    fn read_git_file(&self, name: &str) -> Option<Vec<u8>> {
        read_git_bytes(&self.open_git_file(name)?)
    }

    fn git_entry_missing(&self, name: &str) -> bool {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = std::ffi::CString::new(name).expect("static Git metadata name");
            let mut stat = std::mem::MaybeUninit::uninit();
            let status = unsafe {
                libc::fstatat(
                    self.fd.as_raw_fd(),
                    name.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            status != 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound
        }
        #[cfg(not(unix))]
        {
            std::fs::symlink_metadata(self.canonical.join(name))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        }
    }

    fn open_git_file(&self, name: &str) -> Option<std::fs::File> {
        #[cfg(unix)]
        let file = {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = std::ffi::CString::new(name).ok()?;
            let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
            let raw = unsafe { libc::openat(self.fd.as_raw_fd(), name.as_ptr(), flags) };
            if raw < 0 {
                return None;
            }
            unsafe { std::fs::File::from_raw_fd(raw) }
        };
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            let file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(if is_removal_root(&self.canonical) {
                    7
                } else {
                    3
                }) // allow handle-bound removal only in its scope
                .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
                .open(self.pin.canonical.join(name))
                .ok()?;
            self.pin.verify(&file).ok()?;
            file
        };
        #[cfg(not(any(unix, windows)))]
        let file = {
            let path = self.canonical.join(name);
            if !std::fs::symlink_metadata(&path).ok()?.is_file() {
                return None;
            }
            let file = open_no_follow(&path).ok()?;
            file
        };
        file.metadata().ok()?.is_file().then_some(file)
    }
}

/// Check the opened handle, including the gitfile and both worktree pointers,
/// before interpreting any bytes as a path.
pub(crate) fn checked_git_file_len(file: &std::fs::File, limit: u64) -> Option<u64> {
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Group-writable is a normal umask 002 checkout; world-writable is not.
        if meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o002 != 0
        {
            return None;
        }
    }
    #[cfg(windows)]
    if windows_file_info(file).ok()?.links != 1 || !owned_by_current_windows_user(file) {
        return None;
    }
    Some(meta.len())
}

pub(super) fn read_git_bytes(file: &std::fs::File) -> Option<Vec<u8>> {
    const LIMIT: u64 = 4096;
    let len = checked_git_file_len(file, LIMIT)?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == len).then_some(bytes)
}

#[cfg(target_os = "macos")]
pub(super) fn process_cwd_identity(pid: u32) -> Option<(u64, u64)> {
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let received = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if received != size {
        return None;
    }
    let stat = unsafe { info.assume_init() }.pvi_cdir.vip_vi.vi_stat;
    Some((stat.vst_dev as libc::dev_t as u64, stat.vst_ino))
}

#[cfg(target_os = "linux")]
pub(super) fn process_cwd_identity(pid: u32) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(format!("/proc/{pid}/cwd")).ok()?;
    Some((metadata.dev(), metadata.ino()))
}


#[cfg(all(unix, not(target_os = "linux")))]
impl GitCheckout {
    /// Creation names the child relative to the pinned destination parent, never its route.
    pub(crate) fn bind_destination_parent(
        &self,
        checkout: &CheckoutDir,
        parent: &CheckoutDir,
        command: &mut std::process::Command,
    ) -> Result<()> {
        use std::{os::fd::AsRawFd, os::unix::process::CommandExt};
        command
            .env(
                "GIT_DIR",
                relative_metadata_path(&parent.canonical, &self.dir.canonical),
            )
            .env(
                "GIT_WORK_TREE",
                relative_metadata_path(&parent.canonical, &checkout.canonical),
            );
        if self.common.is_some() {
            command.env(
                "GIT_COMMON_DIR",
                relative_metadata_path(&parent.canonical, &self.common().canonical),
            );
        } else {
            command.env_remove("GIT_COMMON_DIR");
        }
        let fd = parent.fd.as_raw_fd();
        // SAFETY: the destination parent pin lives through spawn.
        unsafe {
            command.pre_exec(move || {
                if libc::fchdir(fd) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(())
    }
}
