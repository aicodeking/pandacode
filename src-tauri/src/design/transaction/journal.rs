//! Recovery journals: where a checkout's journal lives, reading and writing it, and
//! planning (beginning) a transaction over its targets.
use crate::checkout::FileKey;
use crate::design::{COMMENTS, Result};
use crate::design::artboards::require_artboard_absent;
use crate::design::file_io::{checked_read_metadata, read_stable_bytes};
use crate::design::fs::DesignDir;
use sha2::{Digest, Sha256};
use std::{fs, io};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use super::{
    BOARD_CHANGED, Backup, DeleteBoard, DesignTransaction, LiveRevision, MAX_BACKUP, MAX_JOURNAL,
    QuarantineMode, RECOVERY_ERROR, RecoveryRevision, TransactionFile, TransactionTarget,
};
use super::coordination::{recovery_dir, sync_private_dir};
#[cfg(test)]
use super::lock_files::{lock_recovery_state, recovery_lock_path};
#[cfg(windows)]
use super::coordination::retire_journal_windows;

impl DesignDir {
    pub(in crate::design) fn recovery_path(&self) -> Result<PathBuf> {
        let scope = Sha256::digest(
            format!("{}\0{}", self.recovery_identity, self.recovery_branch()).as_bytes(),
        );
        Ok(self
            .recovery_folder(false)?
            .join(format!("{}-{scope:x}.json", self.recovery_key)))
    }

    pub(super) fn recovery_branch(&self) -> &str {
        // A non-Git checkout may move and still recover by its physical identity.
        if self.checkout_is_git {
            &self.checkout_token
        } else {
            ""
        }
    }

    pub(super) fn recovery_folder(&self, create: bool) -> Result<PathBuf> {
        recovery_dir(&self.checkout_root, create)
    }

    pub(in crate::design) fn has_recovery_journals(&self) -> Result<bool> {
        // A parked journal may still protect originals in a displaced directory or branch.
        let prefix = format!("{}-", self.recovery_key);
        let legacy = format!("{}.json", self.recovery_key);
        let entries = match fs::read_dir(self.recovery_folder(false)?) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(RECOVERY_ERROR.into()),
        };
        for entry in entries {
            let name = entry.map_err(|_| RECOVERY_ERROR)?.file_name();
            if name.to_str().is_some_and(|name| {
                name == legacy || (name.starts_with(&prefix) && name.ends_with(".json"))
            }) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[cfg(test)]
    pub(in crate::design) fn recovery_lock_path(&self) -> Result<PathBuf> {
        recovery_lock_path(&self.checkout_root, &self.recovery_key, true)
    }

    #[cfg(test)]
    pub(in crate::design) fn lock_recovery_state(&self) -> Result<File> {
        lock_recovery_state(&self.recovery_lock_path()?, true, true)?
            .ok_or_else(|| RECOVERY_ERROR.into())
    }

    pub(in crate::design) fn pending_transaction(&self) -> Result<Option<DesignTransaction>> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(
            &mut options,
            libc::O_NOFOLLOW | libc::O_NONBLOCK,
        );
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
        let file = match options.open(self.recovery_path()?) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(RECOVERY_ERROR.into()),
        };
        let metadata = file.metadata().map_err(|_| RECOVERY_ERROR)?;
        if !metadata.is_file() {
            return Err(RECOVERY_ERROR.into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err(RECOVERY_ERROR.into());
            }
        }
        let mut bytes = Vec::new();
        file.take(MAX_JOURNAL + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| RECOVERY_ERROR)?;
        if bytes.len() as u64 > MAX_JOURNAL {
            return Err(RECOVERY_ERROR.into());
        }
        let journal: DesignTransaction =
            serde_json::from_slice(&bytes).map_err(|_| RECOVERY_ERROR)?;
        if journal.checkout != self.recovery_key {
            return Err(RECOVERY_ERROR.into());
        }
        Ok(Some(journal))
    }

    pub(in crate::design) fn persist_transaction(&self, transaction: &DesignTransaction) -> Result<()> {
        self.write_journal(transaction, false)?;
        self.transaction.replace(Some(transaction.clone()));
        Ok(())
    }

    pub(super) fn write_journal(&self, transaction: &DesignTransaction, update: bool) -> Result<()> {
        let path = self.recovery_path()?;
        let dir = path.parent().ok_or(RECOVERY_ERROR)?;
        self.recovery_folder(true)?;
        #[cfg(test)]
        {
            // Some crash fixtures create journals directly, bypassing checkout admission.
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.recovery_lock_path()?)
                .map_err(|_| RECOVERY_ERROR)?;
        }
        let bytes = serde_json::to_vec(transaction).map_err(|_| RECOVERY_ERROR)?;
        if bytes.len() as u64 > MAX_JOURNAL {
            return Err(RECOVERY_ERROR.into());
        }
        let temp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x8000_0000);
        let publish = (|| {
            let mut file = options.open(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            #[cfg(not(windows))]
            drop(file);
            if update {
                fs::rename(&temp, &path)?;
            } else {
                // Publish only if no other writer has a pending journal for this scope.
                fs::hard_link(&temp, &path)?;
            }
            #[cfg(windows)]
            file.sync_all()?;
            Ok::<(), io::Error>(())
        })();
        let _ = fs::remove_file(&temp);
        publish.map_err(|_| RECOVERY_ERROR)?;
        if let Err(error) = sync_private_dir(dir) {
            if !update {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn forget_transaction(&self) -> Result<()> {
        let path = self.recovery_path()?;
        #[cfg(windows)]
        retire_journal_windows(&path)?;
        #[cfg(not(windows))]
        fs::remove_file(&path).map_err(|_| RECOVERY_ERROR)?;
        self.transaction.replace(None);
        sync_private_dir(path.parent().ok_or(RECOVERY_ERROR)?)
    }

    /// The journal's observed file (or the absence created by its quarantine) is
    /// the only destination a transaction may replace.
    pub(in crate::design) fn transaction_destination(
        &self,
        name: &str,
        bytes: &[u8],
    ) -> Result<Option<LiveRevision>> {
        let active = self.transaction.borrow();
        let Some(target) = active
            .as_ref()
            .and_then(|journal| journal.target(name, bytes))
        else {
            return Ok(None);
        };
        if let Some(quarantine) = target.quarantine.as_deref() {
            let expected = target.original_key.ok_or(RECOVERY_ERROR)?;
            if self.quarantined_file_matches(quarantine, expected)? != Some(true) {
                return Err(format!("{name} changed before publication."));
            }
            return Ok(Some(LiveRevision::absent()));
        }
        Ok(target.original_revision.map(|revision| LiveRevision {
            revision,
            key: target.original_key,
        }))
    }

    pub(in crate::design) fn record_transaction_stage(
        &self,
        name: &str,
        bytes: &[u8],
        file: &File,
    ) -> Result<()> {
        let mut active = self.transaction.borrow_mut();
        let Some(journal) = active.as_mut() else {
            return Ok(());
        };
        let Some(index) = journal.target_index(name, bytes) else {
            return Ok(());
        };
        let metadata = checked_read_metadata(file)?;
        let key = FileKey::of(file, &metadata)?.ok_or(RECOVERY_ERROR)?;
        journal.files[index].published_key = Some(key);
        self.write_journal(journal, true)
    }

    pub(in crate::design) fn live_revision(&self, name: &str) -> Result<LiveRevision> {
        self.target_snapshot(name, false).map(|(live, _)| live)
    }

    pub(super) fn target_snapshot(&self, name: &str, backup: bool) -> Result<(LiveRevision, Option<Backup>)> {
        use base64::Engine;
        let metadata_only = |key| LiveRevision {
            revision: RecoveryRevision::Metadata(key),
            key: Some(key),
        };
        let file = match self.open_entry(name)? {
            Ok(Some(file)) => file,
            Ok(None) => {
                return Ok((LiveRevision::absent(), None));
            }
            #[cfg(unix)]
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                let stat = self.stat_entry(name)?.ok_or_else(|| error.to_string())?;
                let key = stat.key.ok_or(RECOVERY_ERROR)?;
                return Ok((metadata_only(key), None));
            }
            Err(error) => return Err(error.to_string()),
        };
        let metadata = checked_read_metadata(&file)?;
        let key = FileKey::of(&file, &metadata)?;
        if metadata.len() > MAX_BACKUP {
            return Ok((metadata_only(key.ok_or(RECOVERY_ERROR)?), None));
        }
        let bytes = read_stable_bytes(&file, name, MAX_BACKUP, &metadata)?;
        let modified = metadata.modified().map_err(|err| err.to_string())?;
        let revision = RecoveryRevision::Content(Sha256::digest(&bytes).into(), modified);
        let backup = backup.then(|| Backup {
            bytes: base64::engine::general_purpose::STANDARD.encode(bytes),
            modified,
        });
        Ok((LiveRevision { revision, key }, backup))
    }

    pub(super) fn transaction_file(
        &self,
        name: &str,
        planned: Option<&str>,
        keep_replacement: bool,
    ) -> Result<TransactionFile> {
        let (live, original) = self.target_snapshot(name, planned.is_some())?;
        self.check_metadata_observation(name, live.key)?;
        let original_revision = live.revision;
        let quarantine = (planned.is_some()
            && matches!(original_revision, RecoveryRevision::Metadata(_)))
        .then(|| format!(".quarantine-{}", uuid::Uuid::new_v4().simple()));
        Ok(TransactionFile {
            name: name.into(),
            original,
            original_revision: Some(original_revision),
            original_key: live.key,
            published_key: None,
            planned_digest: planned.map(|text| Sha256::digest(text.as_bytes()).into()),
            replacement: planned.filter(|_| keep_replacement).map(str::to_owned),
            quarantine,
            keep_quarantine: false,
        })
    }

    fn new_artboard_transaction_file(
        &self,
        name: &str,
        bytes: &[u8],
        replacement: Option<String>,
    ) -> Result<TransactionFile> {
        require_artboard_absent(self, name)?;
        #[cfg(test)]
        super::super::tests::after_artboard_revision_check();
        // A concurrent destination never becomes this journal's original.
        Ok(TransactionFile {
            name: name.into(),
            original: None,
            original_revision: Some(RecoveryRevision::Absent),
            original_key: None,
            published_key: None,
            planned_digest: Some(Sha256::digest(bytes).into()),
            replacement,
            quarantine: None,
            keep_quarantine: false,
        })
    }

    pub(super) fn transaction_file_for_target(
        &self,
        target: &TransactionTarget<'_>,
    ) -> Result<TransactionFile> {
        match target.quarantine {
            Some(mode) => {
                let stat = self
                    .stat_file(target.name)?
                    .ok_or("Design file disappeared.")?;
                let key = stat.key.ok_or(RECOVERY_ERROR)?;
                self.check_metadata_observation(target.name, Some(key))?;
                let (quarantine, keep_quarantine) = match mode {
                    QuarantineMode::Temporary => (
                        format!(".quarantine-{}", uuid::Uuid::new_v4().simple()),
                        false,
                    ),
                    QuarantineMode::KeepBackup(backup) => (backup.to_owned(), true),
                };
                Ok(TransactionFile {
                    name: target.name.into(),
                    original: None,
                    original_revision: Some(RecoveryRevision::Metadata(key)),
                    original_key: Some(key),
                    published_key: None,
                    planned_digest: Some(Sha256::digest(target.planned).into()),
                    replacement: None,
                    quarantine: Some(quarantine),
                    keep_quarantine,
                })
            }
            None => {
                let (live, original) = self.target_snapshot(target.name, true)?;
                self.check_metadata_observation(target.name, live.key)?;
                let original_revision = live.revision;
                let quarantine = matches!(original_revision, RecoveryRevision::Metadata(_))
                    .then(|| format!(".quarantine-{}", uuid::Uuid::new_v4().simple()));
                Ok(TransactionFile {
                    name: target.name.into(),
                    original,
                    original_revision: Some(original_revision),
                    original_key: live.key,
                    published_key: None,
                    planned_digest: Some(Sha256::digest(target.planned).into()),
                    replacement: None,
                    quarantine,
                    keep_quarantine: false,
                })
            }
        }
    }

    pub(in crate::design) fn prepare_targets_transaction(
        &self,
        targets: &[TransactionTarget<'_>],
    ) -> Result<DesignTransaction> {
        let files = targets
            .iter()
            .map(|target| self.transaction_file_for_target(target))
            .collect::<Result<_>>()?;
        Ok(DesignTransaction {
            checkout: self.recovery_key.clone(),
            design_dir: self.recovery_identity.clone(),
            checkout_token: self.checkout_token.clone(),
            delete: None,
            files,
            displaced: BTreeMap::new(),
        })
    }

    pub(in crate::design) fn begin_targets_transaction(
        &self,
        targets: &[TransactionTarget<'_>],
    ) -> Result<DesignTransaction> {
        self.begin_prepared_transaction(self.prepare_targets_transaction(targets)?)
    }

    pub(in crate::design) fn begin_create_artboard_transaction(
        &self,
        targets: &[TransactionTarget<'_>],
        name: &str,
        bytes: &[u8],
    ) -> Result<DesignTransaction> {
        let mut transaction = self.prepare_targets_transaction(targets)?;
        transaction.files.push(self.new_artboard_transaction_file(name, bytes, None)?);
        self.begin_prepared_transaction(transaction)
    }

    fn begin_prepared_transaction(&self, transaction: DesignTransaction) -> Result<DesignTransaction> {
        self.persist_transaction(&transaction)?;
        if let Err(reason) = self.quarantine_metadata_targets(&transaction) {
            return Err(self.rollback_failed_write(&transaction, reason));
        }
        Ok(transaction)
    }

    pub(in crate::design) fn prepare_transaction(
        &self,
        targets: &[(&str, &str)],
    ) -> Result<DesignTransaction> {
        let files = targets
            .iter()
            .map(|(name, contents)| self.transaction_file(name, Some(contents), false))
            .collect::<Result<_>>()?;
        Ok(DesignTransaction {
            checkout: self.recovery_key.clone(),
            design_dir: self.recovery_identity.clone(),
            checkout_token: self.checkout_token.clone(),
            delete: None,
            files,
            displaced: BTreeMap::new(),
        })
    }

    pub(in crate::design) fn begin_transaction(&self, targets: &[(&str, &str)]) -> Result<DesignTransaction> {
        let transaction = self.prepare_transaction(targets)?;
        self.persist_transaction(&transaction)?;
        if let Err(reason) = self.quarantine_metadata_targets(&transaction) {
            return Err(self.rollback_failed_write(&transaction, reason));
        }
        Ok(transaction)
    }

    pub(in crate::design) fn begin_delete_transaction(
        &self,
        name: &str,
        revision: FileKey,
        updates: &[(&str, String)],
    ) -> Result<DesignTransaction> {
        self.begin_board_transaction(name, revision, None, updates)
    }

    /// A rename: the delete transaction of `name` that also publishes `created` (the new
    /// file name and its contents, absent before). The journal keeps the new contents, so
    /// recovery after the old name is gone rolls the rename forward, and rollback before
    /// that removes the new file.
    pub(in crate::design) fn begin_rename_transaction(
        &self,
        name: &str,
        revision: FileKey,
        created: (&str, &str),
        updates: &[(&str, String)],
    ) -> Result<DesignTransaction> {
        self.begin_board_transaction(name, revision, Some(created), updates)
    }

    pub(super) fn begin_board_transaction(
        &self,
        name: &str,
        revision: FileKey,
        created: Option<(&str, &str)>,
        updates: &[(&str, String)],
    ) -> Result<DesignTransaction> {
        let delete = DeleteBoard {
            name: name.into(),
            revision,
            quarantine: format!(".backup-{}", uuid::Uuid::new_v4().simple()),
        };
        if self.live_delete_board(&delete)? != Some(true) {
            return Err(BOARD_CHANGED.into());
        }
        let created = created
            .map(|(file, contents)| {
                self.new_artboard_transaction_file(file, contents.as_bytes(), Some(contents.into()))
            })
            .transpose()?;
        let files = created
            .into_iter()
            .map(Ok)
            .chain(["canvas.json", COMMENTS].into_iter().map(|name| {
                let planned = updates
                    .iter()
                    .find_map(|(target, text)| (*target == name).then_some(text.as_str()));
                self.transaction_file(name, planned, true)
            }))
            .collect::<Result<_>>()?;
        let transaction = DesignTransaction {
            checkout: self.recovery_key.clone(),
            design_dir: self.recovery_identity.clone(),
            checkout_token: self.checkout_token.clone(),
            delete: Some(delete),
            files,
            displaced: BTreeMap::new(),
        };
        self.persist_transaction(&transaction)?;
        if let Err(reason) = self.quarantine_metadata_targets(&transaction) {
            return Err(self.rollback_failed_write(&transaction, reason));
        }
        Ok(transaction)
    }

    /// Moves any `RecoveryRevision::Metadata` target (unreadable or `> MAX_BACKUP`) to its
    /// private `.quarantine-*` name before any replacement write begins, so rollback or
    /// crash recovery can atomically restore the original inode. If any later target fails
    /// preflight or quarantine, earlier targets quarantined in this call are immediately
    /// restored back to their live paths before returning the error.
    pub(in crate::design) fn quarantine_metadata_targets(
        &self,
        transaction: &DesignTransaction,
    ) -> Result<()> {
        let mut quarantined: Vec<(&str, &str)> = Vec::new();
        let restore_all = |quarantined: &[(&str, &str)]| {
            let mut restored = false;
            for &(name, quarantine) in quarantined.iter().rev() {
                if self.restore_quarantined_board(quarantine, name).is_ok() {
                    restored = true;
                }
            }
            if restored {
                let _ = self.sync();
            }
        };
        for file in &transaction.files {
            let (Some(RecoveryRevision::Metadata(expected)), Some(quarantine)) =
                (&file.original_revision, file.quarantine.as_deref())
            else {
                continue;
            };
            let current = match self.stat_file(&file.name) {
                Ok(current) => current,
                Err(error) => {
                    restore_all(&quarantined);
                    return Err(error);
                }
            };
            if current.and_then(|stat| stat.key) != Some(*expected) {
                restore_all(&quarantined);
                return Err(format!(
                    "{} changed before the transaction could begin.",
                    file.name
                ));
            }
            if file.keep_quarantine && !matches!(self.stat_file(quarantine), Ok(None)) {
                restore_all(&quarantined);
                return Err(format!("{quarantine} already exists."));
            }
            if let Err(error) = self.rename_file(&file.name, quarantine) {
                restore_all(&quarantined);
                return Err(error);
            }
            match self.quarantined_file_matches(quarantine, *expected) {
                Ok(Some(true)) => {}
                Ok(_) => {
                    let _ = self.restore_quarantined_board(quarantine, &file.name);
                    restore_all(&quarantined);
                    return Err(format!(
                        "{} changed while quarantining its backup.",
                        file.name
                    ));
                }
                Err(error) => {
                    let _ = self.restore_quarantined_board(quarantine, &file.name);
                    restore_all(&quarantined);
                    return Err(error);
                }
            }
            quarantined.push((&file.name, quarantine));
        }
        if !quarantined.is_empty() {
            if let Err(error) = self.sync() {
                restore_all(&quarantined);
                return Err(error);
            }
        }
        Ok(())
    }

}
