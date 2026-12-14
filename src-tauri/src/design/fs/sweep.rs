//! Crash-leftover sweeps, directory syncs and the bounded listing budget.
use crate::design::{MAX_DESIGN_DIR_ENTRIES, Result};
use std::time::UNIX_EPOCH;
use super::DesignDir;
#[cfg(not(unix))]
use std::fs;
#[cfg(unix)]
use crate::checkout::recheck_live_checkout;
#[cfg(unix)]
use crate::design::design_doc::DESIGN_DOC_STAGE_PREFIX;
#[cfg(unix)]
use std::collections::HashMap;
#[cfg(unix)]
use super::{same_two_links, unix_entry_stat};
#[cfg(windows)]
use crate::checkout::{delete_by_handle, owned_by_current_windows_user, windows_file_info, WindowsDir};
#[cfg(windows)]
use crate::design::design_doc::DESIGN_DOC_TMP_PREFIX;

/// A private entry ([`PRIVATE_LEFTOVER_PREFIXES`]) untouched for this long is a crash
/// leftover: every write, delete and reset finishes its staging well within it.
pub(in super::super) const STALE_LEFTOVER_AGE: std::time::Duration = std::time::Duration::from_secs(60);
/// Most leftovers one sweep removes, so a sweep stays bounded; later sweeps take the rest.
pub(super) const SWEEP_REMOVE_LIMIT: usize = 256;

/// Removes crash leftovers with private UUID-based names older than
/// [`STALE_LEFTOVER_AGE`], so they never pile up toward [`MAX_RAW_DESIGN_DIR_ENTRIES`].
/// The caller holds the checkout lock. Best effort and bounded: entries are removed by
/// name in the pinned folder without following links (a link is removed, never its
/// target), a staging folder only once it holds nothing but its `file`, and only entries
/// owned by this user. Returns how many entries were removed.
pub(in super::super) fn sweep_stale_leftovers(dir: &DesignDir) -> usize {
    sweep_leftovers_at(dir, std::time::SystemTime::now())
}

/// [`sweep_stale_leftovers`] as if the clock read `now`.
pub(in super::super) fn sweep_leftovers_at(dir: &DesignDir, now: std::time::SystemTime) -> usize {
    // A pending delete may still hold its board in quarantine.
    if !matches!(dir.has_recovery_journals(), Ok(false)) {
        return 0;
    }
    let mut removed = 0;
    if let Ok(names) = dir.leftover_names() {
        for name in &names {
            if removed >= SWEEP_REMOVE_LIMIT {
                break;
            }
            if dir.remove_stale_leftover(name, now) {
                removed += 1;
            }
        }
        if removed > 0 {
            // Best effort: the removals are only cleanup, never part of a committed change.
            let _ = dir.sync();
        }
    }
    #[cfg(unix)]
    if removed < SWEEP_REMOVE_LIMIT {
        use std::os::fd::AsRawFd;
        removed += sweep_checkout_design_doc_stages_at(
            dir.root_fd.as_raw_fd(),
            now,
            SWEEP_REMOVE_LIMIT - removed,
        );
    }
    removed
}

impl DesignDir {
    /// A legacy publication can leave a private stage linked to its live destination.
    /// Only remove the stage when both names still point to the same two-link file.
    #[cfg(unix)]
    pub(in super::super) fn recover_duplicate_stages(&self) -> Result<()> {
        use std::os::fd::AsRawFd;
        let stages: Vec<_> = self
            .leftover_names()?
            .into_iter()
            .filter(|name| name.starts_with(b".stage-"))
            .filter_map(|name| std::ffi::CString::new(name).ok())
            .collect();
        if stages.is_empty() {
            return Ok(());
        }
        let parent = self.fd.as_raw_fd();
        // A folder over the listing cap can still use the ordinary stale sweep.
        let Ok(names) = self.names() else {
            return Ok(());
        };
        let live: HashMap<_, _> = names
            .into_iter()
            .filter_map(|name| {
                let name = Self::name(&name).ok()?;
                let stat = unix_entry_stat(parent, &name)?;
                (stat.st_mode & libc::S_IFMT == libc::S_IFREG && stat.st_nlink == 2)
                    .then_some(((stat.st_dev, stat.st_ino), name))
            })
            .collect();
        if live.is_empty() {
            return Ok(());
        }
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        let mut removed = false;
        for name in stages {
            if let Some(stat) = unix_entry_stat(parent, &name) {
                removed |= remove_abandoned_stage(parent, &name, &stat, Some(&live));
            }
        }
        if removed {
            self.sync()?;
        }
        Ok(())
    }

    /// The journal supplies the exact private name used to restore this live file.
    #[cfg(unix)]
    pub(in super::super) fn remove_duplicate_quarantine(&self, private: &str, live: &str) -> Result<bool> {
        use std::os::fd::AsRawFd;
        let fd = self.fd.as_raw_fd();
        let (private, live) = (Self::name(private)?, Self::name(live)?);
        if private == live
            || !unix_entry_stat(fd, &private)
                .zip(unix_entry_stat(fd, &live))
                .is_some_and(|(source, target)| same_two_links(&source, &target))
        {
            return Ok(false);
        }
        if unsafe { libc::unlinkat(fd, private.as_ptr(), 0) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(true)
    }

    /// Names of private leftover entries, from at most [`MAX_RAW_DESIGN_DIR_ENTRIES`] raw
    /// entries (plus slack), so a folder already past the listing cap can still be swept.
    pub(super) fn leftover_names(&self) -> Result<Vec<Vec<u8>>> {
        const SCAN_LIMIT: usize = MAX_RAW_DESIGN_DIR_ENTRIES * 2;
        let mut names = Vec::new();
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let raw = unsafe {
                libc::openat(
                    self.fd.as_raw_fd(),
                    c".".as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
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
            struct Entries(*mut libc::DIR);
            impl Drop for Entries {
                fn drop(&mut self) {
                    unsafe { libc::closedir(self.0) };
                }
            }
            let stream = Entries(stream);
            for _ in 0..SCAN_LIMIT {
                let entry = unsafe { libc::readdir(stream.0) };
                if entry.is_null() {
                    break;
                }
                let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
                if is_private_leftover(name.to_bytes()) {
                    names.push(name.to_bytes().to_vec());
                }
            }
        }
        #[cfg(not(unix))]
        {
            for entry in fs::read_dir(self.dir_path())
                .map_err(|e| e.to_string())?
                .take(SCAN_LIMIT)
            {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_private_leftover(name.as_bytes()) {
                    names.push(name.into_bytes());
                }
            }
        }
        Ok(names)
    }

    /// Removes one leftover when it is older than [`STALE_LEFTOVER_AGE`] at `now`.
    pub(super) fn remove_stale_leftover(&self, name: &[u8], now: std::time::SystemTime) -> bool {
        let Ok(now) = now.duration_since(UNIX_EPOCH) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let Ok(component) = std::ffi::CString::new(name) else {
                return false;
            };
            let parent = self.fd.as_raw_fd();
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            let status = unsafe {
                libc::fstatat(
                    parent,
                    component.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if status < 0 {
                return false;
            }
            let st = unsafe { stat.assume_init() };
            // A rename moves the status-change time, so a board just renamed to its delete
            // backup is fresh even though its modification time may be old.
            #[allow(clippy::unnecessary_cast)]
            let touched = (st.st_mtime as i64).max(st.st_ctime as i64);
            let age = i64::try_from(now.as_secs()).unwrap_or(i64::MAX) - touched;
            if age <= STALE_LEFTOVER_AGE.as_secs() as i64 || st.st_uid != unsafe { libc::geteuid() }
            {
                return false;
            }
            match st.st_mode & libc::S_IFMT {
                libc::S_IFREG | libc::S_IFLNK => unsafe {
                    libc::unlinkat(parent, component.as_ptr(), 0) == 0
                },
                libc::S_IFDIR if name.starts_with(b".stage-") => {
                    remove_abandoned_stage(parent, &component, &st, None)
                }
                _ => false,
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, READ_CONTROL,
            };

            let Ok(name) = std::str::from_utf8(name) else {
                return false;
            };
            let Ok(file) = fs::OpenOptions::new()
                .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(self.pin.canonical.join(name))
            else {
                return false;
            };
            let Ok(info) = windows_file_info(&file) else {
                return false;
            };
            if info.attributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0
                || self.pin.verify(&file).is_err()
                || !owned_by_current_windows_user(&file)
            {
                return false;
            }
            let stale = file
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .is_some_and(|modified| now.saturating_sub(modified) > STALE_LEFTOVER_AGE);
            stale && delete_by_handle(&file).is_ok()
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (name, now);
            false
        }
    }
}

#[cfg(unix)]
pub(super) fn remove_abandoned_stage(
    parent: libc::c_int,
    name: &std::ffi::CStr,
    expected: &libc::stat,
    live: Option<&HashMap<(libc::dev_t, libc::ino_t), std::ffi::CString>>,
) -> bool {
    use std::os::fd::IntoRawFd;
    let fd = match crate::tool_images::open_local_directory_at(parent, name) {
        Ok(fd) => fd.into_raw_fd(),
        Err(_) => return false,
    };
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        unsafe { libc::close(fd) };
        return false;
    }
    struct Entries(*mut libc::DIR);
    impl Drop for Entries {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let stream = Entries(stream);
    let owner = unsafe { libc::geteuid() };
    let stage_stat = || {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        let status = unsafe { libc::fstat(fd, stat.as_mut_ptr()) };
        (status == 0).then(|| unsafe { stat.assume_init() })
    };
    let same_stage = |stat: libc::stat| {
        stat.st_dev == expected.st_dev
            && stat.st_ino == expected.st_ino
            && stat.st_ctime == expected.st_ctime
            && stat.st_mtime == expected.st_mtime
            && stat.st_uid == owner
            && stat.st_mode & 0o777 == 0o700
    };
    if !stage_stat().is_some_and(same_stage) {
        return false;
    }
    let mut file = false;
    loop {
        #[cfg(target_os = "linux")]
        let errno = unsafe { libc::__errno_location() };
        #[cfg(target_os = "macos")]
        let errno = unsafe { libc::__error() };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        unsafe {
            *errno = 0
        };
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if unsafe { *errno } != 0 {
                return false;
            }
            break;
        }
        match unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes() {
            b"." | b".." => {}
            b"file" if !file => file = true,
            _ => return false,
        }
    }
    if !unix_entry_stat(parent, name).is_some_and(same_stage) || (live.is_some() && !file) {
        return false;
    }
    if file {
        if !unix_entry_stat(fd, c"file").is_some_and(|stat| {
            stat.st_uid == owner
                && stat.st_mode & libc::S_IFMT == libc::S_IFREG
                && stat.st_mode & 0o022 == 0
                && match live {
                    None => stat.st_nlink == 1,
                    Some(live) => live
                        .get(&(stat.st_dev, stat.st_ino))
                        .and_then(|name| unix_entry_stat(parent, name))
                        .is_some_and(|target| same_two_links(&stat, &target)),
                }
        }) {
            return false;
        }
        if unsafe { libc::unlinkat(fd, c"file".as_ptr(), 0) } != 0 {
            return false;
        }
    }
    // Removing the file changed the stage timestamps. Recheck the identity alone.
    unix_entry_stat(parent, name).is_some_and(|stat| {
        stat.st_dev == expected.st_dev
            && stat.st_ino == expected.st_ino
            && stat.st_uid == owner
            && stat.st_mode & 0o777 == 0o700
            && unsafe { libc::unlinkat(parent, name.as_ptr(), libc::AT_REMOVEDIR) } == 0
    })
}

/// Flushes the directory `fd` so a rename into it survives a power loss. `EINTR` retries;
/// `EINVAL` and `EROFS` mean the filesystem cannot sync a directory, which leaves the
/// already-published file as durable as that filesystem allows.
#[cfg(unix)]
pub(in super::super) fn sync_directory(fd: libc::c_int) -> Result<()> {
    loop {
        if unsafe { libc::fsync(fd) } == 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EINVAL | libc::EROFS) => return Ok(()),
            _ => return Err(format!("Could not flush the design folder: {error}")),
        }
    }
}

/// Raw entries a design-folder listing reads before it gives up, staging directories and
/// delete backups included: enumeration stays bounded even if crashes leaked many of them.
pub(in super::super) const MAX_RAW_DESIGN_DIR_ENTRIES: usize = 4096;

/// Prefixes of entries private to design writes: `.stage-*` directories (Unix atomic
/// writes), `.tmp-*` files (Windows atomic writes), `.backup-*` files (a board being
/// deleted, removed once the delete settles) and `.quarantine-*` files (an unreadable or
/// oversized original quarantined for transactional rollback). A crash can leave any of them behind.
pub(super) const PRIVATE_LEFTOVER_PREFIXES: [&[u8]; 4] = [b".stage-", b".tmp-", b".backup-", b".quarantine-"];

/// Removes crash-leftover `.pandacode-design-doc-stage-<uuid>` directories in the checkout
/// root older than [`STALE_LEFTOVER_AGE`]. Strictly inspects only entries matching
/// [`DESIGN_DOC_STAGE_PREFIX`] + UUID v4, never follows symlinks (`AT_SYMLINK_NOFOLLOW`),
/// only removes real private (`0o700`) directories owned by this user containing at most a
/// single private regular `file`, and never touches user files or symlinks.
#[cfg(unix)]
fn sweep_checkout_design_doc_stages_at(
    parent: libc::c_int,
    now: std::time::SystemTime,
    limit: usize,
) -> usize {
    if limit == 0 {
        return 0;
    }
    let Ok(now) = now.duration_since(UNIX_EPOCH) else {
        return 0;
    };
    const SCAN_LIMIT: usize = MAX_RAW_DESIGN_DIR_ENTRIES * 2;
    let raw = unsafe {
        libc::openat(
            parent,
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return 0;
    }
    let stream = unsafe { libc::fdopendir(raw) };
    if stream.is_null() {
        unsafe { libc::close(raw) };
        return 0;
    }
    struct Entries(*mut libc::DIR);
    impl Drop for Entries {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let stream = Entries(stream);
    let mut candidates = Vec::new();
    for _ in 0..SCAN_LIMIT {
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        if is_design_doc_stage_name(name.to_bytes()) {
            candidates.push(name.to_owned());
        }
    }
    drop(stream);
    let owner = unsafe { libc::geteuid() };
    let mut removed = 0;
    for component in candidates {
        if removed >= limit {
            break;
        }
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        let status = unsafe {
            libc::fstatat(
                parent,
                component.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if status < 0 {
            continue;
        }
        let st = unsafe { stat.assume_init() };
        if st.st_mode & libc::S_IFMT != libc::S_IFDIR || st.st_uid != owner {
            continue;
        }
        #[allow(clippy::unnecessary_cast)]
        let touched = (st.st_mtime as i64).max(st.st_ctime as i64);
        let age = i64::try_from(now.as_secs()).unwrap_or(i64::MAX) - touched;
        if age <= STALE_LEFTOVER_AGE.as_secs() as i64 {
            continue;
        }
        if remove_abandoned_stage(parent, &component, &st, None) {
            removed += 1;
        }
    }
    if removed > 0 {
        let _ = sync_directory(parent);
    }
    removed
}

fn is_uuid_v4_simple(suffix: &[u8]) -> bool {
    // Uuid::new_v4().simple() uses 32 lowercase hex digits, version 4 and the RFC variant.
    suffix.len() == 32
        && suffix[12] == b'4'
        && matches!(suffix[16], b'8' | b'9' | b'a' | b'b')
        && suffix
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl crate::checkout::CheckoutDir {
    /// Best-effort bounded sweep of stale `DESIGN.md` staging leftovers in the checkout root
    /// older than [`STALE_LEFTOVER_AGE`] at `now`. The caller holds the checkout lock.
    pub(in super::super) fn sweep_design_doc_leftovers_at(
        &self,
        now: std::time::SystemTime,
    ) -> usize {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            sweep_checkout_design_doc_stages_at(self.fd.as_raw_fd(), now, SWEEP_REMOVE_LIMIT)
        }
        #[cfg(windows)]
        {
            sweep_checkout_design_doc_tmps_at(&self.pin, now, SWEEP_REMOVE_LIMIT)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = now;
            0
        }
    }
}

/// Removes crash-leftover `.pandacode-design-doc-tmp-<uuid>` files in the checkout root
/// older than [`STALE_LEFTOVER_AGE`]. Refuses reparse points, directories, hardlinks, and
/// files outside the pinned checkout or not owned by the current Windows user.
#[cfg(windows)]
fn sweep_checkout_design_doc_tmps_at(
    pin: &WindowsDir,
    now: std::time::SystemTime,
    limit: usize,
) -> usize {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, READ_CONTROL,
    };

    if limit == 0 {
        return 0;
    }
    let Ok(now) = now.duration_since(UNIX_EPOCH) else {
        return 0;
    };
    const SCAN_LIMIT: usize = MAX_RAW_DESIGN_DIR_ENTRIES * 2;
    let Ok(entries) = fs::read_dir(&pin.canonical) else {
        return 0;
    };
    let mut candidates = Vec::new();
    for entry in entries.take(SCAN_LIMIT) {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if is_design_doc_tmp_name(name.as_bytes()) {
            candidates.push(name.to_owned());
        }
    }
    let mut removed = 0;
    for name in candidates {
        if removed >= limit {
            break;
        }
        let Ok(file) = fs::OpenOptions::new()
            .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(pin.canonical.join(&name))
        else {
            continue;
        };
        let Ok(info) = windows_file_info(&file) else {
            continue;
        };
        if info.attributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0
            || info.links != 1
            || pin.verify(&file).is_err()
            || !owned_by_current_windows_user(&file)
        {
            continue;
        }
        let stale = file
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .is_some_and(|modified| now.saturating_sub(modified) > STALE_LEFTOVER_AGE);
        if stale && delete_by_handle(&file).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(windows)]
fn is_design_doc_tmp_name(name: &[u8]) -> bool {
    name.strip_prefix(DESIGN_DOC_TMP_PREFIX.as_bytes())
        .is_some_and(is_uuid_v4_simple)
}

#[cfg(unix)]
fn is_design_doc_stage_name(name: &[u8]) -> bool {
    name.strip_prefix(DESIGN_DOC_STAGE_PREFIX.as_bytes())
        .is_some_and(is_uuid_v4_simple)
}

pub(super) fn is_private_leftover(name: &[u8]) -> bool {
    PRIVATE_LEFTOVER_PREFIXES
        .iter()
        .find_map(|&prefix| name.strip_prefix(prefix))
        .is_some_and(is_uuid_v4_simple)
}

/// Counts a design-folder listing. Leftover private entries ([`PRIVATE_LEFTOVER_PREFIXES`])
/// are skipped before the [`MAX_DESIGN_DIR_ENTRIES`] cap, so they never crowd out real
/// artboards; only the generous [`MAX_RAW_DESIGN_DIR_ENTRIES`] bound counts them.
#[derive(Default)]
pub(super) struct DirEntryBudget {
    pub(super) names: Vec<String>,
    pub(super) raw: usize,
    pub(super) counted: usize,
}

impl DirEntryBudget {
    pub(super) fn push(&mut self, name: &[u8]) -> Result<()> {
        self.raw += 1;
        if self.raw > MAX_RAW_DESIGN_DIR_ENTRIES {
            return Err("Design folder has too many entries.".into());
        }
        if name == b".txn.json" || is_private_leftover(name) {
            return Ok(());
        }
        self.counted += 1;
        if self.counted > MAX_DESIGN_DIR_ENTRIES {
            return Err("Design folder has too many entries.".into());
        }
        if let Ok(name) = std::str::from_utf8(name) {
            self.names.push(name.to_owned());
        }
        Ok(())
    }
}
