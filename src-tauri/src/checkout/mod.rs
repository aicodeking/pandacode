//! Checkout identity, pinning and the per-checkout lock, shared by Design, Search, Git,
//! terminals and Connect: identity and opening here, the Git binding in [`git`], the locks
//! and pins in [`locks`] and handle-bound removal in [`removal`].
//!
//! Dependency direction: this module depends on nothing in `crate::design`. The neutral
//! file primitives Design also uses ([`FileKey`], [`open_no_follow`], the Windows directory
//! pins) live here, in [`files`] and `windows_dir`. Design's recovery-state lock reaches the
//! checkout locks only through the hook it registers at startup ([`recovery_hook`]), which
//! each checkout lock asks for state to hold so a pending design transaction settles before
//! Git or anything else changes the checkout. Without a registered hook the locks behave the
//! same, minus that settling.
use crate::task_mode_gate::lock_order::{self, Rank};
#[cfg(windows)]
use std::cell::RefCell;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex, Weak},
};

mod files;
mod git;
mod locks;
mod recovery_hook;
mod removal;
mod stored;
#[cfg(windows)]
mod windows_dir;
pub(crate) use files::*;
pub(crate) use git::*;
pub(crate) use locks::*;
pub(crate) use recovery_hook::*;
pub(crate) use stored::*;
#[cfg(windows)]
pub(crate) use windows_dir::*;

type Result<T> = std::result::Result<T, String>;

pub(crate) const CHECKOUT_CHANGED: &str = "Design checkout changed. Reload before editing.";

/// Runs Search, Git and Connect-read checkout opens in `action` under
/// [`MountPolicy::Any`](crate::tool_images::MountPolicy): the same pinned root and no-follow
/// component opens as Design, but NFS, SMB, 9p and FUSE mounts, Windows UNC paths and mapped
/// drives are accepted. Design writes and recovery inside it still require a local mount.
pub(crate) fn with_any_mount<T>(action: impl FnOnce() -> T) -> T {
    crate::tool_images::with_mount_policy(crate::tool_images::MountPolicy::Any, action)
}

/// Restores [`MountPolicy::Local`](crate::tool_images::MountPolicy::Local) inside `run`, even
/// when a caller widened the thread's policy via [`with_any_mount`].
pub(crate) fn with_local_only<T>(run: impl FnOnce() -> T) -> T {
    crate::tool_images::with_mount_policy(crate::tool_images::MountPolicy::Local, run)
}

/// Verifies that an already-pinned [`CheckoutDir`] lives on a local mount, using the pinned
/// directory descriptor/handle directly so a checkout opened under [`with_any_mount`] cannot
/// bypass Design's local-mount restriction when an aliased path resolves into Design.
pub(crate) fn require_local_mount_in(checkout: &CheckoutDir) -> Result<()> {
    let unavailable = || "Checkout is unavailable.".to_owned();
    if !local_git_path(checkout.canonical_path()) {
        return Err(unavailable());
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        crate::tool_images::require_local_directory(checkout.fd.as_raw_fd())
            .map_err(|_| unavailable())?;
    }
    #[cfg(windows)]
    {
        let live = WindowsDir::final_path(&checkout.pin.file).map_err(|_| unavailable())?;
        if live != checkout.pin.canonical || !local_git_path(&live) {
            return Err(unavailable());
        }
    }
    Ok(())
}

pub(crate) fn any_mount() -> bool {
    crate::tool_images::mount_policy() == crate::tool_images::MountPolicy::Any
}

pub(crate) struct CheckoutDir {
    pub(crate) canonical: PathBuf,
    #[cfg(unix)]
    pub(crate) fd: std::os::fd::OwnedFd,
    #[cfg(unix)]
    pub(crate) identity: (u64, u64),
    #[cfg(windows)]
    pub(crate) pin: WindowsDir,
}

#[derive(PartialEq, Eq)]
pub(crate) struct CheckoutIdentity {
    pub(crate) canonical: PathBuf,
    #[cfg(unix)]
    pub(crate) file: (u64, u64),
    #[cfg(windows)]
    pub(crate) file: (u32, u32, u32),
}

impl CheckoutIdentity {
    /// Whether both name the same directory on disk, whatever path spelled it: the OS
    /// identity alone (`(dev, ino)` on Unix, volume and file id on Windows), the key the
    /// per-checkout design lock uses. Elsewhere only the canonical path is known.
    pub(crate) fn same_directory(&self, other: &Self) -> bool {
        #[cfg(any(unix, windows))]
        {
            self.file == other.file
        }
        #[cfg(not(any(unix, windows)))]
        {
            self.canonical == other.canonical
        }
    }

    /// The same directory identity under another path spelling (a case variant, say).
    #[cfg(test)]
    pub(crate) fn respelled(&self, canonical: PathBuf) -> Self {
        CheckoutIdentity {
            canonical,
            #[cfg(any(unix, windows))]
            file: self.file,
        }
    }
}

impl CheckoutDir {
    pub(crate) fn identity(&self) -> CheckoutIdentity {
        CheckoutIdentity {
            canonical: self.canonical.clone(),
            #[cfg(unix)]
            file: self.identity,
            #[cfg(windows)]
            file: self.pin.identity,
        }
    }

    pub(crate) fn canonical_path(&self) -> &Path {
        &self.canonical
    }

    #[cfg(windows)]
    pub(crate) fn windows_final_path(file: &std::fs::File) -> std::io::Result<PathBuf> {
        WindowsDir::final_path(file).map_err(std::io::Error::other)
    }

    #[cfg(windows)]
    pub(crate) fn windows_raw_handle(&self) -> *mut std::ffi::c_void {
        use std::os::windows::io::AsRawHandle;
        self.pin.file.as_raw_handle()
    }

    #[cfg(unix)]
    pub(crate) fn child_cwd_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.fd.as_fd()
    }

    /// Confirm the spawned harness and the live path name this same pinned checkout.
    pub(crate) fn verify_child_cwd(&self, root: &Path, pid: Option<u32>) -> Result<()> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if pid.and_then(process_cwd_identity) != Some(self.identity) {
            return Err(CHECKOUT_CHANGED.into());
        }
        // Windows holds handles that deny deletion for every ancestor through spawn.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = pid;
        recheck_live_checkout(root, &self.token())
    }

    pub(crate) fn token(&self) -> String {
        self.token_and_branch().0
    }

    pub(crate) fn token_and_branch(&self) -> (String, bool) {
        if let Some(git) = resolve_git_checkout(self) {
            let head = read_git_head(&git.dir);
            return (
                self.token_for_head(head.as_deref(), Some(&git)),
                head.is_some(),
            );
        }
        (self.token_for_head(None, None), false)
    }

    fn token_for_head(&self, head: Option<&[u8]>, registration: Option<&GitCheckout>) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.canonical.hash(&mut hasher);
        if let Some(head) = head {
            head_identity(head).hash(&mut hasher);
        }
        if let Some(registration) = registration {
            checkout_key(registration.common()).hash(&mut hasher);
            checkout_key(&registration.dir).hash(&mut hasher);
            registration.dir.canonical.file_name().hash(&mut hasher);
        }
        let path_hash = hasher.finish();
        format!("{}:{path_hash:016x}", self.physical_key().replace('-', ":"))
    }

    pub(crate) fn physical_key(&self) -> String {
        #[cfg(unix)]
        {
            let (dev, ino) = self.identity;
            format!("unix-{dev:x}-{ino:x}")
        }
        #[cfg(windows)]
        {
            let (volume, high, low) = self.pin.identity;
            format!("win-{volume:x}-{high:x}-{low:x}")
        }
        #[cfg(not(any(unix, windows)))]
        {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hasher = DefaultHasher::new();
            self.canonical.hash(&mut hasher);
            format!("path-{:016x}", hasher.finish())
        }
    }
}

/// The part of HEAD that names the checkout's position: the symbolic ref when a branch
/// is checked out (so switching branches changes the token), or one fixed value when HEAD
/// is detached. A detached HEAD holds a commit id, and hashing that would make every commit
/// made there (and every unrelated `git commit`/`reset` that moves it) invalidate the
/// `expectedCheckout` of open boards although the checkout is the same; design files carry
/// their own revisions for content changes.
fn head_identity(head: &[u8]) -> &[u8] {
    let value = head.trim_ascii_end();
    if value.starts_with(b"ref: ") {
        value
    } else {
        b"detached"
    }
}

/// Rejects relative paths and `..` traversal before any OS open or lexical normalization.
pub(crate) fn validate_checkout_path(path: &Path) -> Result<()> {
    use std::path::Component;
    if !path.is_absolute()
        || (!any_mount() && !local_git_path(path))
        || path.components().any(|part| {
            part == Component::ParentDir || part == Component::Normal(std::ffi::OsStr::new(".."))
        })
    {
        return Err("Checkout is unavailable.".to_owned());
    }
    Ok(())
}

pub(crate) fn open_checkout_dir(root: &Path) -> Result<CheckoutDir> {
    open_checkout_dir_if_present(root)?.ok_or_else(|| "Checkout is unavailable.".to_owned())
}

pub(crate) fn open_checkout_dir_if_present(root: &Path) -> Result<Option<CheckoutDir>> {
    validate_checkout_path(root)?;
    #[cfg(not(windows))]
    let unavailable = || "Checkout is unavailable.".to_owned();
    #[cfg(unix)]
    {
        use std::{
            os::{
                fd::{AsRawFd, FromRawFd, OwnedFd},
                unix::ffi::OsStrExt,
            },
            path::Component,
        };

        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let raw = unsafe { libc::open(c"/".as_ptr(), flags) };
        if raw < 0 {
            return Err(unavailable());
        }
        let mut fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let policy = crate::tool_images::mount_policy();
        crate::tool_images::require_directory_mount(fd.as_raw_fd(), policy)
            .map_err(|_| unavailable())?;
        let mut canonical = PathBuf::from("/");
        for component in root.components() {
            let Component::Normal(part) = component else {
                continue;
            };
            let name = std::ffi::CString::new(part.as_bytes()).map_err(|_| unavailable())?;
            #[cfg(any(target_os = "linux", test))]
            let opened = {
                let path = canonical.join(part);
                let ancestor = (path != root).then_some(path.as_path());
                crate::tool_images::open_checkout_directory_at(fd.as_raw_fd(), &name, policy, ancestor)
            };
            #[cfg(not(any(target_os = "linux", test)))]
            let opened = crate::tool_images::open_directory_at(fd.as_raw_fd(), &name, policy);
            #[cfg(target_os = "macos")]
            let opened = if opened.as_ref().is_err_and(|error| {
                matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
            }) && canonical == Path::new("/")
                && macos_private_alias(fd.as_raw_fd(), &name)
            {
                fd = crate::tool_images::open_directory_at(fd.as_raw_fd(), c"private", policy)
                    .map_err(|_| unavailable())?;
                canonical.push("private");
                crate::tool_images::open_directory_at(fd.as_raw_fd(), &name, policy)
            } else {
                opened
            };
            fd = match opened {
                Ok(fd) => fd,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err(unavailable()),
            };
            canonical.push(part);
        }
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(unavailable());
        }
        let stat = unsafe { stat.assume_init() };
        Ok(Some(CheckoutDir {
            canonical,
            fd,
            // `dev_t` and `ino_t` widths differ across unix targets.
            #[allow(clippy::unnecessary_cast)]
            identity: (stat.st_dev as u64, stat.st_ino as u64),
        }))
    }
    #[cfg(windows)]
    {
        let root: PathBuf = root.components().collect();
        Ok(WindowsDir::open_if_present(&root)?.map(|pin| CheckoutDir {
            canonical: pin.canonical.clone(),
            pin,
        }))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let root: PathBuf = root.components().collect();
        match std::fs::symlink_metadata(&root) {
            Ok(meta) if meta.is_dir() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(unavailable()),
        }
        Ok(Some(CheckoutDir {
            canonical: root.canonicalize().map_err(|_| unavailable())?,
        }))
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_private_alias(root: std::os::fd::RawFd, name: &std::ffi::CStr) -> bool {
    let expected = match name.to_bytes() {
        b"var" => b"private/var",
        b"tmp" => b"private/tmp",
        b"etc" => b"private/etc",
        _ => return false,
    };
    // One extra byte distinguishes the exact target from a truncated prefix.
    let mut target = [0u8; 12];
    let size = unsafe {
        libc::readlinkat(
            root,
            name.as_ptr(),
            target.as_mut_ptr().cast(),
            target.len(),
        )
    };
    size == expected.len() as isize && &target[..expected.len()] == expected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_local_only_restores_local_policy_and_require_local_mount_in_checks_pinned_checkout() {
        let dir = std::env::temp_dir().join(format!(
            "pandacode-checkout-local-mount-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let root = std::fs::canonicalize(&dir).unwrap();

        assert!(!any_mount());
        with_any_mount(|| {
            assert!(any_mount());
            with_local_only(|| {
                assert!(!any_mount());
            });
            assert!(any_mount());
        });
        assert!(!any_mount());

        // Local mount passes require_local_mount_in even if opened inside with_any_mount.
        let local_pinned = with_any_mount(|| open_checkout_dir(&root)).unwrap();
        require_local_mount_in(&local_pinned).unwrap();

        // Simulated remote mount: with_any_mount can open the checkout, but require_local_mount_in
        // and with_local_only reject it.
        crate::tool_images::with_simulated_remote_mounts(|| {
            with_any_mount(|| {
                let remote_pinned = open_checkout_dir(&root).unwrap();
                assert_eq!(
                    require_local_mount_in(&remote_pinned).unwrap_err(),
                    "Checkout is unavailable."
                );
                let reopened = with_local_only(|| open_checkout_dir(&root));
                assert_eq!(reopened.err().as_deref(), Some("Checkout is unavailable."));
            });
        });

        let _ = std::fs::remove_dir_all(&root);
    }
}
