//! The pinned `.pandacode/design` directory and its revisioned file I/O.
use crate::checkout::{in_checkout, CheckoutDir, FileKey};
#[cfg(not(unix))]
use crate::checkout::NOT_REGULAR;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use super::{DIR, Result};
use super::checkout_recovery::{lock_design_write, recover_design_snapshot};
use super::transaction::{DesignTransaction, LiveRevision};
#[cfg(windows)]
use crate::checkout::WindowsDir;
#[cfg(unix)]
use std::{
    os::fd::{AsRawFd, OwnedFd},
    os::unix::fs::MetadataExt,
};
use std::fs;

mod entries;
mod write;
mod sweep;
pub(super) use sweep::sweep_stale_leftovers;
#[cfg(unix)]
pub(super) use sweep::sync_directory;
#[cfg(test)]
pub(super) use sweep::{STALE_LEFTOVER_AGE, sweep_leftovers_at};
#[cfg(all(test, unix))]
pub(super) use sweep::MAX_RAW_DESIGN_DIR_ENTRIES;

pub(super) struct DesignDir {
    pub(super) recovery_key: String,
    pub(super) recovery_identity: String,
    pub(super) checkout_root: PathBuf,
    pub(super) checkout_token: String,
    pub(super) checkout_is_git: bool,
    pub(super) transaction: std::cell::RefCell<Option<DesignTransaction>>,
    metadata_reads: std::cell::RefCell<BTreeMap<String, Option<FileKey>>>,
    recovery_lock: Option<Arc<fs::File>>,
    #[cfg(unix)]
    pub(super) fd: OwnedFd,
    #[cfg(unix)]
    root_fd: OwnedFd,
    #[cfg(unix)]
    root_device: u64,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(not(any(unix, windows)))]
    pub(super) path: PathBuf,
    #[cfg(windows)]
    pub(super) pin: WindowsDir,
}

pub(super) fn open_design_dir_read(root: &Path) -> Result<Option<DesignDir>> {
    let dir = in_checkout(root, |checkout| DesignDir::open_in(checkout, false))?;
    recover_design_snapshot(root, dir.as_ref())?;
    Ok(dir)
}

/// Whether the checkout at `root` holds a real `.pandacode/design` folder: each component is
/// opened relative to the pinned checkout handle without following links, so a linked
/// `.pandacode` or `design` (or anything that is not a folder) does not count. Nothing is
/// created or recovered. Anything that cannot be verified counts as no folder, which is the
/// closed answer for the bot gate that asks (`session_policy`).
pub(crate) fn has_design_folder(root: &Path) -> bool {
    in_checkout(root, |checkout| DesignDir::open_in(checkout, false))
        .is_ok_and(|dir| dir.is_some())
}

#[cfg(test)]
pub(super) fn design_dir(root: &Path, create: bool) -> Result<Option<DesignDir>> {
    in_checkout(root, |checkout| DesignDir::open_in(checkout, create))
}

/// The caller has authorized the mutation and holds the checkout lock.
pub(super) fn design_dir_for_write(root: &Path, create: bool) -> Result<Option<DesignDir>> {
    let lock = lock_design_write(root)?;
    let mut dir = in_checkout(root, |checkout| DesignDir::open_in(checkout, create))?;
    if let Some(dir) = &mut dir {
        dir.recover_transaction()?;
        dir.recovery_lock = Some(lock);
    }
    Ok(dir)
}

#[cfg(unix)]
pub(super) fn rename_noreplace(
    from_dirfd: libc::c_int,
    from: &std::ffi::CStr,
    to_dirfd: libc::c_int,
    to: &std::ffi::CStr,
) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let status = unsafe {
        libc::renameatx_np(
            from_dirfd,
            from.as_ptr(),
            to_dirfd,
            to.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            from_dirfd,
            from.as_ptr(),
            to_dirfd,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        if status == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(libc::ENOSYS | libc::ENOTSUP | libc::EINVAL)
        ) {
            return Err(error);
        }
    }
    // On filesystems without exclusive rename, link without clobbering the destination.
    // Recovery removes a second name if a crash interrupts the fallback.
    if unsafe { libc::linkat(from_dirfd, from.as_ptr(), to_dirfd, to.as_ptr(), 0) } != 0
        || unsafe { libc::unlinkat(from_dirfd, from.as_ptr(), 0) } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn unix_entry_stat(dir: libc::c_int, entry: &std::ffi::CStr) -> Option<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let status = unsafe {
        libc::fstatat(
            dir,
            entry.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    (status == 0).then(|| unsafe { stat.assume_init() })
}

#[cfg(unix)]
fn same_two_links(a: &libc::stat, b: &libc::stat) -> bool {
    a.st_mode & libc::S_IFMT == libc::S_IFREG
        && b.st_mode & libc::S_IFMT == libc::S_IFREG
        && a.st_nlink == 2
        && b.st_nlink == 2
        && a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
}

#[cfg(unix)]
const DESIGN_MOUNT_CROSSING: &str =
    "The Design folder must be on the checkout's mount. A mount point inside the checkout is not allowed.";

#[cfg(unix)]
fn check_design_device(checkout: u64, opened: u64) -> Result<()> {
    (checkout == opened).then_some(()).ok_or_else(|| DESIGN_MOUNT_CROSSING.into())
}

#[cfg(all(test, unix))]
#[test]
fn design_mount_check_requires_the_checkout_device() {
    assert!(check_design_device(17, 17).is_ok());
    assert_eq!(check_design_device(17, 18).unwrap_err(), DESIGN_MOUNT_CROSSING);
}

#[cfg(target_os = "linux")]
fn open_linux_design_component(parent: libc::c_int, part: &std::ffi::CStr) -> std::io::Result<OwnedFd> {
    use std::os::fd::FromRawFd;

    // Bind mounts can share a device number. Disallow the crossing during lookup itself.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64;
    how.resolve = libc::RESOLVE_NO_XDEV | libc::RESOLVE_NO_SYMLINKS;
    let raw = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent,
            part.as_ptr(),
            &how,
            std::mem::size_of_val(&how),
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let probe = unsafe { OwnedFd::from_raw_fd(raw as libc::c_int) };
    crate::tool_images::open_local_directory_at(probe.as_raw_fd(), c".")
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn design_mount_walk_refuses_to_cross_into_proc() {
    let root = fs::File::open("/").unwrap();
    let error = open_linux_design_component(root.as_raw_fd(), c"proc").unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EXDEV));
}

#[cfg(unix)]
fn open_unix_design_dir(root: &OwnedFd, root_device: u64, create: bool) -> Result<Option<OwnedFd>> {
    let mut fd = None;
    for part in [c".pandacode", c"design"] {
        let parent = fd.as_ref().unwrap_or(root).as_raw_fd();
        if create {
            if unsafe { libc::mkdirat(parent, part.as_ptr(), 0o700) } == 0 {
                sync_directory(parent)?;
            } else {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(error.to_string());
                }
            }
        }
        #[cfg(target_os = "linux")]
        let opened = open_linux_design_component(parent, part);
        #[cfg(not(target_os = "linux"))]
        let opened = crate::tool_images::open_local_directory_at(parent, part);
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
                return Err(DESIGN_MOUNT_CROSSING.into());
            }
            Err(error) if error.raw_os_error() == Some(libc::ENOSYS) => {
                return Err(format!("Could not verify the Design folder's mount: {error}"));
            }
            Err(error) => return Err(format!("{DIR} must be a folder, not a link: {error}")),
        };
        let file = fs::File::from(opened);
        check_design_device(root_device, file.metadata().map_err(|error| error.to_string())?.dev())?;
        fd = Some(file.into());
    }
    Ok(fd)
}

impl DesignDir {
    /// A pinned descriptor stays writable even if its directory has been moved.
    pub(super) fn check_live_design_dir(&self) -> Result<()> {
        #[cfg(unix)]
        {
            const CHANGED: &str =
                "Design checkout changed. The Design folder moved or was replaced. Reload and retry.";
            let live = open_unix_design_dir(&self.root_fd, self.root_device, false)
                .map_err(|_| CHANGED)?
                .ok_or(CHANGED)?;
            let metadata = fs::File::from(live).metadata().map_err(|_| CHANGED)?;
            if (metadata.dev(), metadata.ino()) != self.identity {
                return Err(CHANGED.into());
            }
        }
        Ok(())
    }

    pub(super) fn open_in(checkout: &CheckoutDir, create: bool) -> Result<Option<Self>> {
        #[cfg(unix)]
        {
            let root_device = checkout.identity.0;
            let Some(fd) = open_unix_design_dir(&checkout.fd, root_device, create)? else {
                return Ok(None);
            };
            let file = fs::File::from(fd);
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            let birth = metadata.created().ok();
            let (checkout_token, checkout_is_git) = checkout.token_and_branch();
            Ok(Some(DesignDir {
                fd: file.into(),
                root_fd: checkout.fd.try_clone().map_err(|error| error.to_string())?,
                root_device,
                identity: (metadata.dev(), metadata.ino()),
                recovery_key: checkout.physical_key(),
                recovery_identity: format!("{:x}:{:x}:{birth:?}", metadata.dev(), metadata.ino()),
                checkout_root: checkout.canonical.clone(),
                checkout_token,
                checkout_is_git,
                transaction: Default::default(),
                metadata_reads: Default::default(),
                recovery_lock: None,
            }))
        }
        #[cfg(not(unix))]
        {
            #[cfg(windows)]
            let mut parent = &checkout.pin;
            #[cfg(windows)]
            let mut child = None;
            let mut path = checkout.canonical.clone();
            for part in DIR.split('/') {
                path.push(part);
                match fs::symlink_metadata(&path) {
                    Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                        return Err(NOT_REGULAR.into())
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                        fs::create_dir(&path).map_err(|e| e.to_string())?
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e.to_string()),
                }
                #[cfg(windows)]
                {
                    let next = parent.open_child(&path)?;
                    parent = child.insert(next);
                }
            }
            #[cfg(windows)]
            let pin = child.ok_or(NOT_REGULAR)?;
            #[cfg(windows)]
            let recovery_identity = {
                let (volume, high, low) = pin.identity;
                format!("{volume:x}:{high:x}:{low:x}")
            };
            #[cfg(not(windows))]
            let recovery_identity = path.to_string_lossy().into_owned();
            let (checkout_token, checkout_is_git) = checkout.token_and_branch();
            Ok(Some(DesignDir {
                #[cfg(not(windows))]
                path,
                recovery_key: checkout.physical_key(),
                recovery_identity,
                checkout_root: checkout.canonical.clone(),
                checkout_token,
                checkout_is_git,
                transaction: Default::default(),
                metadata_reads: Default::default(),
                recovery_lock: None,
                #[cfg(windows)]
                pin,
            }))
        }
    }
}

pub(super) fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

pub(super) fn js_revision(hash: u64) -> u64 {
    (hash & ((1u64 << 53) - 1)).max(1)
}

pub(super) fn file_fingerprint(bytes: &[u8], metadata: &fs::Metadata) -> Result<u64> {
    let modified = metadata.modified().map_err(|e| e.to_string())?;
    Ok(file_fingerprint_at(bytes, metadata.len(), modified))
}

fn file_fingerprint_at(bytes: &[u8], len: u64, modified: SystemTime) -> u64 {
    let nanos = modified
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    fingerprint_with_metadata(nanos, len, bytes)
}

/// Artboard revisions also identify the file that was read, so a replacement
/// with the same contents and modification time cannot satisfy a stale guard.
pub(super) fn artboard_file_revision(
    bytes: &[u8],
    metadata: &fs::Metadata,
    key: Option<FileKey>,
) -> Result<u64> {
    let modified = metadata.modified().map_err(|e| e.to_string())?;
    Ok(artboard_file_revision_at(bytes, metadata.len(), modified, key))
}

pub(super) fn artboard_file_revision_at(
    bytes: &[u8],
    len: u64,
    modified: SystemTime,
    key: Option<FileKey>,
) -> u64 {
    let fingerprint = file_fingerprint_at(bytes, len, modified);
    let fingerprint = match key {
        Some(key) => fnv1a(
            [fingerprint, key.dev, key.ino]
                .into_iter()
                .flat_map(u64::to_le_bytes),
        ),
        None => fingerprint,
    };
    js_revision(fingerprint)
}

pub(super) fn fingerprint_with_metadata(mtime_nanos: u128, len: u64, bytes: &[u8]) -> u64 {
    fnv1a(
        mtime_nanos
            .to_le_bytes()
            .into_iter()
            .chain(len.to_le_bytes())
            .chain(fnv1a(bytes.iter().copied()).to_le_bytes()),
    )
}

/// A failed atomic write, and whether its rename had already published the new file
/// (so the target now holds the new bytes even though the write reports an error).
#[derive(Debug)]
pub(super) struct WriteError {
    pub(super) message: String,
    pub(super) published: bool,
}

pub(super) const ARTBOARD_PUBLICATION_CONFLICT: &str =
    "Artboard conflict: it changed during publication. Reload before saving.";

struct GuardedPublication<'a> {
    expected: &'a LiveRevision,
    receipt: Option<&'a mut Option<LiveRevision>>,
    artboard: bool,
    before_rename: Option<&'a dyn Fn() -> Result<()>>,
}

impl GuardedPublication<'_> {
    fn publish(
        &self,
        dir: &DesignDir,
        name: &str,
        publish: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if self.artboard {
            #[cfg(all(test, unix))]
            super::tests::before_artboard_publication();
            dir.with_guarded_destination(
                name,
                self.expected,
                || ARTBOARD_PUBLICATION_CONFLICT.into(),
                publish,
            )
        } else {
            dir.with_guarded_destination(
                name,
                self.expected,
                || format!("{name} changed during publication. Reload before saving."),
                publish,
            )
        }
    }
}
impl From<String> for WriteError {
    fn from(message: String) -> Self {
        Self {
            message,
            published: false,
        }
    }
}
impl From<&str> for WriteError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl From<WriteError> for String {
    fn from(error: WriteError) -> Self {
        error.message
    }
}

pub(super) struct DesignStat {
    pub(super) len: u64,
    pub(super) modified: std::time::SystemTime,
    /// The file's identity and timestamps, where the platform reports them.
    pub(super) key: Option<FileKey>,
}
impl DesignStat {
    pub(super) fn revision(&self) -> u64 {
        self.key.map_or_else(
            || {
                let time = self.modified.duration_since(UNIX_EPOCH).unwrap_or_default();
                js_revision(fnv1a(
                    self.len
                        .to_le_bytes()
                        .into_iter()
                        .chain(time.as_nanos().to_le_bytes()),
                ))
            },
            |key| key.revision(),
        )
    }

    pub(super) fn len(&self) -> u64 {
        self.len
    }
}

impl FileKey {
    /// A revision for a file too large to hash, from its key alone (no byte is read).
    pub(super) fn revision(&self) -> u64 {
        js_revision(fnv1a(
            [self.dev, self.ino, self.len]
                .into_iter()
                .flat_map(u64::to_le_bytes)
                .chain(
                    [self.mtime.0, self.mtime.1, self.ctime.0, self.ctime.1]
                        .into_iter()
                        .flat_map(i64::to_le_bytes),
                ),
        ))
    }
}
