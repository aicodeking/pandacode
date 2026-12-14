//! Atomic, revision-guarded writes, publications, renames and unlinks in the pinned folder.
use crate::checkout::{recheck_live_checkout, FileKey};
use crate::design::{COMMENTS, Result};
use crate::design::transaction::{LiveRevision, TransactionTarget};
use std::fs;
use super::{ARTBOARD_PUBLICATION_CONFLICT, DesignDir, GuardedPublication, WriteError};
use super::sweep::DirEntryBudget;
#[cfg(any(unix, windows))]
use crate::design::file_io::bump_modified;
#[cfg(windows)]
use crate::design::file_io::hard_linked_file;
#[cfg(test)]
use super::DesignStat;
#[cfg(unix)]
use super::{rename_noreplace, same_two_links, unix_entry_stat};
#[cfg(unix)]
use super::sweep::sync_directory;
#[cfg(windows)]
use crate::checkout::{
    delete_by_handle, open_file_for_delete_or_rename, rename_by_handle, set_file_information,
    HARD_LINKED,
};

impl DesignDir {
    pub(in super::super) fn write_atomic(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.write_atomic_with_mtime(name, bytes, None)
    }

    pub(in super::super) fn write_atomic_with_mtime(
        &self,
        name: &str,
        bytes: &[u8],
        modified: Option<std::time::SystemTime>,
    ) -> Result<()> {
        self.write_atomic_reporting(name, bytes, modified)
            .map_err(String::from)
    }

    /// Whether `name` is no longer the version `before` described (created, removed or
    /// replaced), as after a write whose error came once its rename had published.
    #[cfg(test)]
    pub(in super::super) fn entry_changed(&self, name: &str, before: Option<&DesignStat>) -> Result<bool> {
        Ok(match (self.stat_file(name)?, before) {
            (None, None) => false,
            (Some(now), Some(before)) => {
                now.len != before.len || now.modified != before.modified || now.key != before.key
            }
            _ => true,
        })
    }

    pub(super) fn observe_metadata(
        &self,
        name: &str,
        key: impl FnOnce() -> Result<Option<FileKey>>,
    ) -> Result<()> {
        if self.recovery_lock.is_some()
            && matches!(
                name,
                "canvas.json" | "tokens.json" | "tokens.css" | "system.md" | COMMENTS
            )
            && !self.metadata_reads.borrow().contains_key(name)
        {
            self.metadata_reads
                .borrow_mut()
                .insert(name.to_owned(), key()?);
        }
        Ok(())
    }

    pub(in super::super) fn check_metadata_observation(
        &self,
        name: &str,
        current: Option<FileKey>,
    ) -> Result<()> {
        if self
            .metadata_reads
            .borrow()
            .get(name)
            .is_some_and(|key| *key != current)
        {
            return Err(format!(
                "{name} changed since it was read. Reload before saving."
            ));
        }
        Ok(())
    }

    pub(in super::super) fn clear_metadata_observation(&self, name: &str) {
        self.metadata_reads.borrow_mut().remove(name);
    }

    /// Reports whether a failure came after the replacement reached the checkout.
    pub(in super::super) fn write_atomic_reporting(
        &self,
        name: &str,
        bytes: &[u8],
        modified: Option<std::time::SystemTime>,
    ) -> std::result::Result<(), WriteError> {
        self.write_atomic_checked(name, bytes, modified, None)
    }

    /// Checks external inputs after staging and immediately before publishing the file.
    pub(in super::super) fn write_atomic_checked(
        &self,
        name: &str,
        bytes: &[u8],
        modified: Option<std::time::SystemTime>,
        before_rename: Option<&dyn Fn() -> Result<()>>,
    ) -> std::result::Result<(), WriteError> {
        // Ordinary comment updates used to roll back against a newly read path after
        // publishing. Journal them like the other metadata to roll back only our file.
        if name == COMMENTS
            && modified.is_none()
            && self.recovery_lock.is_some()
            && self.transaction.borrow().is_none()
        {
            let transaction =
                self.begin_targets_transaction(&[TransactionTarget::replace(name, bytes)])?;
            return self
                .run_transaction_with_artboard(transaction, None, || {
                    self.publish_atomic(name, bytes, modified, before_rename)
                })
                .map_err(WriteError::from);
        }
        self.publish_atomic(name, bytes, modified, before_rename)
    }

    fn publish_atomic(
        &self,
        name: &str,
        bytes: &[u8],
        modified: Option<std::time::SystemTime>,
        before_rename: Option<&dyn Fn() -> Result<()>>,
    ) -> std::result::Result<(), WriteError> {
        let journal = self.transaction_destination(name, bytes)?;
        let expected = match journal {
            Some(expected) => expected,
            None => {
                let live = self.live_revision(name)?;
                self.check_metadata_observation(name, live.key)?;
                live
            }
        };
        self.write_staged(
            name,
            bytes,
            modified,
            GuardedPublication {
                expected: &expected,
                receipt: None,
                artboard: name.ends_with(".html"),
                before_rename,
            },
        )
    }

    pub(in super::super) fn publish_artboard(
        &self,
        name: &str,
        bytes: &[u8],
        expected: &LiveRevision,
        receipt: &mut Option<LiveRevision>,
    ) -> std::result::Result<(), WriteError> {
        if self
            .transaction_destination(name, bytes)?
            .is_some_and(|original| original != *expected)
        {
            return Err(ARTBOARD_PUBLICATION_CONFLICT.into());
        }
        self.write_staged(
            name,
            bytes,
            None,
            GuardedPublication {
                expected,
                receipt: Some(receipt),
                artboard: true,
                before_rename: None,
            },
        )
    }

    pub(in super::super) fn write_recovery_file(
        &self,
        name: &str,
        bytes: &[u8],
        modified: Option<std::time::SystemTime>,
        expected: &LiveRevision,
    ) -> Result<()> {
        self.write_staged(
            name,
            bytes,
            modified,
            GuardedPublication {
                expected,
                receipt: None,
                artboard: false,
                before_rename: None,
            },
        )
        .map_err(String::from)
    }

    pub(super) fn write_staged(
        &self,
        name: &str,
        bytes: &[u8],
        modified: Option<std::time::SystemTime>,
        mut guard: GuardedPublication<'_>,
    ) -> std::result::Result<(), WriteError> {
        use std::io::Write;
        let component = Self::name(name)?;
        let previous = self.stat_entry(name)?;
        let receipt = guard.receipt.take();
        let record = |file: &fs::File| -> Result<()> {
            self.clear_metadata_observation(name);
            if let Some(receipt) = receipt {
                *receipt = Some(LiveRevision::published(file, bytes)?);
            }
            Ok(())
        };
        #[cfg(test)]
        super::super::tests::atomic_write_hook(name, false)?;
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            use std::os::unix::fs::MetadataExt;

            let check_live_dir = || {
                // A write restoring an original mtime is rolling back in the pinned folder.
                if modified.is_none() {
                    self.check_live_design_dir()?;
                }
                Ok::<(), String>(())
            };
            check_live_dir()?;
            let stage_name =
                std::ffi::CString::new(format!(".stage-{}", uuid::Uuid::new_v4().simple()))
                    .unwrap();
            let parent = self.fd.as_raw_fd();
            if unsafe { libc::mkdirat(parent, stage_name.as_ptr(), 0o700) } < 0 {
                return Err(std::io::Error::last_os_error().to_string().into());
            }
            let mut published = false;
            let result = (|| {
                let stage = fs::File::from(
                    crate::tool_images::open_local_directory_at(parent, &stage_name)
                        .map_err(|e| e.to_string())?,
                );
                let metadata = stage.metadata().map_err(|e| e.to_string())?;
                if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o777 != 0o700
                {
                    return Err("Design staging directory is not private.".into());
                }
                let temp = c"file";
                let raw = unsafe {
                    libc::openat(
                        stage.as_raw_fd(),
                        temp.as_ptr(),
                        libc::O_WRONLY
                            | libc::O_CREAT
                            | libc::O_EXCL
                            | libc::O_NOFOLLOW
                            | libc::O_CLOEXEC,
                        0o600,
                    )
                };
                if raw < 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                let mut file = unsafe { fs::File::from_raw_fd(raw) };
                let publication = (|| {
                    file.write_all(bytes).map_err(|e| e.to_string())?;
                    if let Some(modified) = modified {
                        file.set_modified(modified).map_err(|e| e.to_string())?;
                    } else {
                        bump_modified(&file, previous.as_ref())?;
                    }
                    // Data and mtime reach the disk before the name does, so a power loss
                    // never publishes an empty canvas.json or comments.json.
                    file.sync_all().map_err(|e| e.to_string())?;
                    Self::verify_entry(&stage, temp, &file)?;
                    guard.publish(self, name, || {
                        // An editor may have recreated the name after quarantine.
                        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
                        if modified.is_none() {
                            self.record_transaction_stage(name, bytes, &file)?;
                        }
                        check_live_dir()?;
                        if let Some(check) = guard.before_rename {
                            check()?;
                        }
                        if let Err(error) =
                            rename_noreplace(stage.as_raw_fd(), temp, parent, &component)
                        {
                            // The legacy fallback can publish before failing to remove the stage link.
                            published = unix_entry_stat(stage.as_raw_fd(), temp)
                                .zip(unix_entry_stat(parent, &component))
                                .is_some_and(|(source, target)| same_two_links(&source, &target));
                            return Err(
                                if guard.artboard
                                    && error.kind() == std::io::ErrorKind::AlreadyExists
                                {
                                    ARTBOARD_PUBLICATION_CONFLICT.into()
                                } else {
                                    error.to_string()
                                },
                            );
                        }
                        published = true;
                        #[cfg(test)]
                        super::super::tests::after_live_design_rename(name);
                        record(&file)?;
                        Self::verify_entry(&self.fd, &component, &file)
                    })?;
                    Self::verify_entry(&self.fd, &component, &file)?;
                    #[cfg(test)]
                    super::super::tests::atomic_write_hook(name, true)?;
                    // The rename itself is durable only once the folder is flushed.
                    sync_directory(parent)?;
                    check_live_dir()
                })();
                if publication.is_err() {
                    unsafe { libc::unlinkat(stage.as_raw_fd(), temp.as_ptr(), 0) };
                }
                publication
            })();
            // Best effort: once the file is published the write is committed, so a staging
            // directory left behind (hidden, skipped by listings) never turns it into an error.
            let _ = unsafe { libc::unlinkat(parent, stage_name.as_ptr(), libc::AT_REMOVEDIR) };
            result.map_err(|message| WriteError { message, published })
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const GENERIC_READ: u32 = 0x80000000;
            const GENERIC_WRITE: u32 = 0x40000000;
            const FILE_DISPOSITION_INFO: i32 = 4;
            const DELETE: u32 = 0x00010000;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
            let _ = component;
            let temp = self
                .pin
                .canonical
                .join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH)
                .create_new(true)
                .open(&temp)
                .map_err(|e| e.to_string())?;
            let mut published = false;
            let result = (|| -> Result<()> {
                self.pin.verify(&file)?;
                if hard_linked_file(&file)? {
                    return Err(HARD_LINKED.into());
                }
                file.write_all(bytes).map_err(|e| e.to_string())?;
                if let Some(modified) = modified {
                    file.set_modified(modified).map_err(|e| e.to_string())?;
                } else {
                    bump_modified(&file, previous.as_ref())?;
                }
                // NTFS can defer its automatic write time until the write handle closes.
                // Pin the timestamp before recording a revision that will outlive that handle.
                let timestamp = file
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .map_err(|error| error.to_string())?;
                file.set_modified(timestamp)
                    .map_err(|error| error.to_string())?;
                // Flush data and mtime before publication, then flush the published handle
                // to order the name change ahead of subsequent transaction steps.
                file.sync_all().map_err(|e| e.to_string())?;
                guard.publish(self, name, || {
                    recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
                    if modified.is_none() {
                        self.record_transaction_stage(name, bytes, &file)?;
                    }
                    if let Some(check) = guard.before_rename {
                        check()?;
                    }
                    rename_by_handle(&file, &self.pin, name, false)?;
                    published = true;
                    #[cfg(test)]
                    super::super::tests::after_live_design_rename(name);
                    record(&file)?;
                    file.sync_all().map_err(|error| error.to_string())
                })
            })();
            if let Err(error) = result {
                if published {
                    return Err(WriteError {
                        message: error,
                        published,
                    });
                }
                return match set_file_information(
                    &file,
                    FILE_DISPOSITION_INFO,
                    (&1u8 as *const u8).cast(),
                    1,
                ) {
                    Ok(()) => Err(error.into()),
                    Err(cleanup) => Err(format!(
                        "{error}; could not remove temporary design file: {cleanup}"
                    )
                    .into()),
                };
            }
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (component, previous, bytes, modified, guard, record);
            Err(WriteError::from(
                "Atomic design writes are unsupported on this platform.",
            ))
        }
    }
    /// Moves an existing safe file within this pinned directory (also used for
    /// oversized recovery backups, which must never be loaded into memory).
    pub(in super::super) fn rename_file(&self, from: &str, to: &str) -> Result<()> {
        let source = Self::name(from)?;
        let target = Self::name(to)?;
        self.stat_file(from)?.ok_or("Design file disappeared.")?;
        self.stat_file(to)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if unsafe {
                libc::renameat(
                    self.fd.as_raw_fd(),
                    source.as_ptr(),
                    self.fd.as_raw_fd(),
                    target.as_ptr(),
                )
            } < 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            let _ = (source, target);
            let file = open_file_for_delete_or_rename(&self.pin, from)?;
            rename_by_handle(&file, &self.pin, to, true)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (source, target);
            fs::rename(self.path.join(from), self.path.join(to)).map_err(|e| e.to_string())
        }
    }

    /// Restore a file that changed between stat and quarantine without replacing a
    /// newer file that may have appeared in the meantime.
    pub(in super::super) fn restore_quarantined_board(&self, backup: &str, name: &str) -> Result<()> {
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        let source = Self::name(backup)?;
        let target = Self::name(name)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let fd = self.fd.as_raw_fd();
            rename_noreplace(fd, &source, fd, &target)
                .map_err(|error| format!("Could not restore the quarantined artboard: {error}"))?;
            self.sync()
        }
        #[cfg(windows)]
        {
            let _ = (source, target);
            let file = open_file_for_delete_or_rename(&self.pin, backup)
                .map_err(|_| "Could not restore the quarantined artboard.".to_owned())?;
            rename_by_handle(&file, &self.pin, name, false)
                .map_err(|_| "Could not restore the quarantined artboard.".into())
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (source, target);
            fs::hard_link(self.path.join(backup), self.path.join(name))
                .and_then(|()| fs::remove_file(self.path.join(backup)))
                .map_err(|_| "Could not restore the quarantined artboard.".into())
        }
    }

    /// Move a quarantine to a durable, exclusive name outside the stale-file sweep.
    pub(in super::super) fn preserve_recovery_file(&self, name: &str) -> Result<String> {
        let saved = format!(".recovery-conflict-{}", uuid::Uuid::new_v4().simple());
        self.rename_file(name, &saved)
            .map_err(|error| format!("Could not preserve {name}: {error}"))?;
        Ok(saved)
    }

    pub(in super::super) fn unlink_file(&self, name: &str) -> Result<()> {
        let component = Self::name(name)?;
        self.stat_file(name)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if unsafe { libc::unlinkat(self.fd.as_raw_fd(), component.as_ptr(), 0) } < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            let _ = component;
            let file = open_file_for_delete_or_rename(&self.pin, name)?;
            delete_by_handle(&file)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = component;
            fs::remove_file(self.path.join(name)).map_err(|e| e.to_string())
        }
    }
    pub(in super::super) fn names(&self) -> Result<Vec<String>> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // A fresh open file description avoids sharing the readdir offset.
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
            let dir = unsafe { libc::fdopendir(raw) };
            if dir.is_null() {
                unsafe {
                    libc::close(raw);
                }
                return Err(std::io::Error::last_os_error().to_string());
            }
            struct Entries(*mut libc::DIR);
            impl Drop for Entries {
                fn drop(&mut self) {
                    unsafe {
                        libc::closedir(self.0);
                    }
                }
            }
            let dir = Entries(dir);
            let mut entries = DirEntryBudget::default();
            loop {
                let entry = unsafe { libc::readdir(dir.0) };
                if entry.is_null() {
                    break;
                }
                let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
                if matches!(name.to_bytes(), b"." | b"..") {
                    continue;
                }
                entries.push(name.to_bytes())?;
            }
            Ok(entries.names)
        }
        #[cfg(not(unix))]
        {
            let mut entries = DirEntryBudget::default();
            for entry in fs::read_dir(self.dir_path()).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                entries.push(entry.file_name().to_string_lossy().as_bytes())?;
            }
            Ok(entries.names)
        }
    }
}

impl DesignDir {
    /// Flushes this folder, so renames and unlinks in it survive a power loss. Windows
    /// cannot flush a directory handle; NTFS journals the metadata change itself.
    pub(in super::super) fn sync(&self) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            sync_directory(self.fd.as_raw_fd())
        }
        #[cfg(not(unix))]
        {
            Ok(())
        }
    }
}
