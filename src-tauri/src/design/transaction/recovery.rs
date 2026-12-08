//! Running, finishing, rolling back and recovering design transactions.
use crate::checkout::{recheck_live_checkout, FileKey};
use crate::design::Result;
use crate::design::fs::{DesignDir, WriteError};
use crate::design::rename::RENAME_CHANGED;
use std::collections::BTreeMap;
use std::time::SystemTime;
use super::{
    BOARD_CHANGED, DeleteBoard, DesignTransaction, DisplacedFile, LiveRevision, ObservedTarget,
    RECOVERY_ERROR, RecoveryRevision, TargetState,
};

impl DesignDir {
    /// Reconcile a guarded publication interrupted between moving its destination and
    /// unlinking the displaced file. Never replace a destination recreated by an editor.
    pub(super) fn recover_displaced_files(&self, transaction: &DesignTransaction) -> Result<bool> {
        let mut removed = false;
        for (name, displaced) in &transaction.displaced {
            if self.quarantined_file_matches(&displaced.path, displaced.key)? != Some(true) {
                continue;
            }
            let target = transaction.files.iter().find(|file| file.name == *name);
            let live = self.live_revision(name)?;
            match live.revision {
                RecoveryRevision::Absent => {
                    if let Some(board) = &transaction.delete {
                        if self.delete_board_state(board)? == (None, None) {
                            self.transaction.replace(Some(transaction.clone()));
                            self.finish_irreversible_delete(transaction)?;
                            return Ok(true);
                        }
                    }
                    self.restore_quarantined_board(&displaced.path, name)?
                }
                _ if target.is_some_and(|file| file.matches_publication(&live)) => {
                    self.unlink_file(&displaced.path)?;
                    removed = true;
                }
                _ => {}
            }
        }
        if removed {
            self.sync()?;
        }
        Ok(false)
    }

    #[cfg(unix)]
    pub(super) fn recover_duplicate_quarantines(&self, transaction: &DesignTransaction) -> Result<()> {
        let mut removed = false;
        for (name, displaced) in &transaction.displaced {
            removed |= self.remove_duplicate_quarantine(&displaced.path, name)?;
        }
        if let Some(board) = &transaction.delete {
            removed |= self.remove_duplicate_quarantine(&board.quarantine, &board.name)?;
        }
        for file in &transaction.files {
            if let Some(quarantine) = &file.quarantine {
                removed |= self.remove_duplicate_quarantine(quarantine, &file.name)?;
            }
        }
        if removed {
            self.sync()?;
        }
        Ok(())
    }

    /// Restores any `RecoveryRevision::Metadata` target whose live path is `Absent` while
    /// its `.quarantine-*` backup still matches `expected`, plus any quarantined delete board
    /// whose live path is absent while its `.backup-*` file still exists. Used whenever
    /// abandoning a journal (e.g. a sibling was externally mutated into a third state) so no
    /// quarantined file is ever stranded for `sweep_stale_leftovers` to unlink.
    pub(super) fn restore_stranded_quarantines(&self, transaction: &DesignTransaction) -> Result<()> {
        let mut restored = false;
        if let Some(board) = &transaction.delete {
            if self.live_delete_board(board)?.is_none()
                && self.stat_file(&board.quarantine)?.is_some()
            {
                self.restore_quarantined_board(&board.quarantine, &board.name)?;
                restored = true;
            }
        }
        for file in transaction.files.iter().rev() {
            let (Some(RecoveryRevision::Metadata(expected)), Some(quarantine)) =
                (&file.original_revision, file.quarantine.as_deref())
            else {
                continue;
            };
            if !matches!(self.stat_file(&file.name), Ok(None)) {
                continue;
            }
            if matches!(
                self.quarantined_file_matches(quarantine, *expected),
                Ok(Some(true))
            ) {
                self.restore_quarantined_board(quarantine, &file.name)?;
                restored = true;
            }
        }
        if restored {
            self.sync()?;
        }
        Ok(())
    }

    /// A temporary quarantine left by rollback has no live destination. Keep it under
    /// a durable name before releasing the journal's protection from the leftover sweep.
    pub(super) fn finish_transaction(&self, transaction: &DesignTransaction, committed: bool) -> Result<()> {
        let mut conflicts = Vec::new();
        let mut preserve = |target: &str, quarantine: &str, expected: FileKey| -> Result<()> {
            if let Some(matches) = self.quarantined_file_matches(quarantine, expected)? {
                if !committed || !matches {
                    let saved = self.preserve_recovery_file(quarantine)?;
                    conflicts.push(format!("{target} kept as {saved}"));
                }
            }
            Ok(())
        };
        if let Some(board) = &transaction.delete {
            preserve(&board.name, &board.quarantine, board.revision)?;
        }
        for file in &transaction.files {
            if file.keep_quarantine {
                continue;
            }
            if let (Some(RecoveryRevision::Metadata(expected)), Some(quarantine)) =
                (&file.original_revision, file.quarantine.as_deref())
            {
                preserve(&file.name, quarantine, *expected)?;
            }
        }
        if !conflicts.is_empty() {
            self.sync()?;
        }
        self.forget_transaction()?;
        if committed {
            self.cleanup_quarantines(transaction);
        }
        if conflicts.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Design recovery preserved files with conflicts: {}.",
                conflicts.join(", ")
            ))
        }
    }

    /// Best-effort removal of quarantined originals after a transaction has durably committed
    /// and its journal has been forgotten. Any leftover is hidden and swept on later writes.
    pub(super) fn cleanup_quarantines(&self, transaction: &DesignTransaction) {
        let mut removed = false;
        if let Some(board) = &transaction.delete {
            if self.quarantined_board_matches(board) == Ok(Some(true))
                && self.unlink_file(&board.quarantine).is_ok()
            {
                removed = true;
            }
        }
        for file in &transaction.files {
            if file.keep_quarantine {
                continue;
            }
            if let Some(quarantine) = file.quarantine.as_deref() {
                if matches!(self.stat_file(quarantine), Ok(Some(_)))
                    && self.unlink_file(quarantine).is_ok()
                {
                    removed = true;
                }
            }
        }
        if removed {
            let _ = self.sync();
        }
    }

    pub(super) fn metadata_key_matches(current: FileKey, expected: FileKey) -> bool {
        // Rename can change ctime. The file's other identity fields must agree.
        FileKey {
            ctime: expected.ctime,
            ..current
        } == expected
    }

    pub(super) fn quarantined_file_matches(
        &self,
        quarantine: &str,
        expected: FileKey,
    ) -> Result<Option<bool>> {
        Ok(self.stat_file(quarantine)?.map(|stat| {
            stat.key
                .is_some_and(|current| Self::metadata_key_matches(current, expected))
        }))
    }

    /// The exact filename must still exist, including on case-insensitive filesystems.
    /// A changed revision is distinct from a board already removed by the transaction.
    pub(super) fn live_delete_board(&self, board: &DeleteBoard) -> Result<Option<bool>> {
        if !self.names()?.contains(&board.name) {
            return Ok(None);
        }
        Ok(self
            .stat_file(&board.name)?
            .map(|stat| stat.key == Some(board.revision)))
    }

    pub(super) fn remove_delete_board(&self, board: &DeleteBoard) -> Result<()> {
        match self.live_delete_board(board)? {
            Some(false) => return Err(BOARD_CHANGED.into()),
            Some(true) => self.rename_file(&board.name, &board.quarantine)?,
            None => {}
        }
        if let Some(matches) = self.quarantined_board_matches(board)? {
            if !matches {
                self.restore_quarantined_board(&board.quarantine, &board.name)?;
                return Err(BOARD_CHANGED.into());
            }
        }
        Ok(())
    }

    pub(super) fn quarantined_board_matches(&self, board: &DeleteBoard) -> Result<Option<bool>> {
        self.quarantined_file_matches(&board.quarantine, board.revision)
    }

    pub(in crate::design) fn run_transaction(
        &self,
        transaction: DesignTransaction,
        write: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.run_transaction_with_artboard(transaction, None, || write().map_err(WriteError::from))
    }

    pub(in crate::design) fn run_transaction_with_artboard(
        &self,
        transaction: DesignTransaction,
        artboard: Option<&str>,
        write: impl FnOnce() -> std::result::Result<(), WriteError>,
    ) -> Result<()> {
        self.run_transaction_with_receipt(transaction, artboard, write)
            .map(|_| ())
    }

    pub(in crate::design) fn run_rename_transaction(
        &self,
        transaction: DesignTransaction,
        write: impl FnOnce() -> Result<()>,
    ) -> Result<(FileKey, SystemTime)> {
        self.run_transaction_with_receipt(transaction, None, || write().map_err(WriteError::from))?
            .ok_or_else(|| RENAME_CHANGED.into())
    }

    fn run_transaction_with_receipt(
        &self,
        transaction: DesignTransaction,
        artboard: Option<&str>,
        write: impl FnOnce() -> std::result::Result<(), WriteError>,
    ) -> Result<Option<(FileKey, SystemTime)>> {
        if let Err(error) = write() {
            // A conflict before publication leaves the live artboard with its editor,
            // even if the editor happened to write exactly the planned bytes.
            return Err(self.rollback_failed_write_preserving(
                &transaction,
                error.message,
                artboard.filter(|_| !error.published),
            ));
        }
        if let Err(reason) = self.sync() {
            return Err(self.rollback_failed_write(&transaction, reason));
        }
        if let Some(board) = &transaction.delete {
            if let Err(reason) = self.remove_delete_board(board) {
                // Put back any quarantined board before rolling back metadata.
                // A failed restore keeps the journal.
                match self.stat_file(&board.quarantine) {
                    Ok(Some(_)) => {
                        if let Err(rollback) =
                            self.restore_quarantined_board(&board.quarantine, &board.name)
                        {
                            return Err(format!("{reason}; rollback failed: {rollback}"));
                        }
                    }
                    Ok(None) => {}
                    Err(rollback) => return Err(format!("{reason}; rollback failed: {rollback}")),
                }
                return Err(self.rollback_failed_write(&transaction, reason));
            }
            // Keep the backup until finish_transaction durably retires the journal.
            self.sync()?;
        }
        // The source backup is still recoverable here. Use the stage identity from
        // the updated journal before retiring it, including when finishing recovery.
        let receipt = self.rename_publication(&transaction)
            .and_then(|receipt| {
                self.check_live_design_dir()?;
                Ok(receipt)
            })
            .map_err(|reason| self.rollback_failed_write(&transaction, reason))?;
        self.finish_transaction(&transaction, true)?;
        Ok(receipt)
    }

    fn rename_publication(
        &self,
        transaction: &DesignTransaction,
    ) -> Result<Option<(FileKey, SystemTime)>> {
        let active = self.transaction.borrow();
        let transaction = active.as_ref().unwrap_or(transaction);
        if transaction.delete.is_none() {
            return Ok(None);
        }
        let Some(destination) = transaction.files.iter().find(|file| {
            file.name.ends_with(".html") && file.replacement.is_some()
        }) else {
            return Ok(None);
        };
        let live = self.live_revision(&destination.name).map_err(|_| RENAME_CHANGED)?;
        match (live.key, &live.revision) {
            (Some(key), RecoveryRevision::Content(_, modified))
                if destination.matches_publication(&live) => Ok(Some((key, *modified))),
            _ => Err(RENAME_CHANGED.into()),
        }
    }

    pub(in crate::design) fn rollback_failed_write(
        &self,
        transaction: &DesignTransaction,
        reason: String,
    ) -> String {
        self.rollback_failed_write_preserving(transaction, reason, None)
    }

    pub(super) fn rollback_failed_write_preserving(
        &self,
        transaction: &DesignTransaction,
        reason: String,
        unpublished: Option<&str>,
    ) -> String {
        let result = (|| {
            let active = self.transaction.borrow().clone();
            let transaction = active.as_ref().unwrap_or(transaction);
            if let Some(board) = &transaction.delete {
                if self.delete_board_state(board)? == (None, None) {
                    return self.finish_irreversible_delete(transaction);
                }
            }
            if self.recover_displaced_files(transaction)? {
                return Ok(());
            }
            let states = self.matching_targets(transaction, unpublished);
            #[cfg(test)]
            super::super::tests::after_recovery_classification();
            if self.rollback_transaction(transaction, &states)? {
                return Ok(());
            }
            self.restore_stranded_quarantines(transaction)?;
            self.finish_transaction(transaction, false)
        })();
        match result {
            Ok(()) => reason,
            Err(rollback) => format!("{reason}; rollback failed: {rollback}"),
        }
    }

    pub(in crate::design) fn recover_transaction(&self) -> Result<()> {
        #[cfg(unix)]
        self.recover_duplicate_stages()?;
        let Some(transaction) = self.pending_transaction()? else {
            return Ok(());
        };
        if transaction.design_dir != self.recovery_identity
            || (self.checkout_is_git && transaction.checkout_token != self.checkout_token)
        {
            return Ok(());
        }
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        #[cfg(unix)]
        self.recover_duplicate_quarantines(&transaction)?;
        let delete_state = transaction
            .delete
            .as_ref()
            .map(|board| self.delete_board_state(board).map(|state| (board, state)))
            .transpose()?;
        // With neither the board nor its backup present, restoring displaced
        // metadata would let a future board inherit the deleted board's pins.
        if matches!(delete_state, Some((_, (None, None)))) {
            self.transaction.replace(Some(transaction.clone()));
            return self.finish_irreversible_delete(&transaction);
        }
        if self.recover_displaced_files(&transaction)? {
            return Ok(());
        }
        let states = self.matching_targets(&transaction, None);
        let has_conflict = states.iter().any(Option::is_none);
        #[cfg(test)]
        super::super::tests::after_recovery_classification();
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        self.transaction.replace(Some(transaction.clone()));
        if has_conflict {
            // Restore every target still owned by the journal while leaving
            // the external edits in place. A failed restore keeps the journal.
            if self.rollback_transaction(&transaction, &states)? {
                return Ok(());
            }
            self.restore_stranded_quarantines(&transaction)?;
            return self.finish_transaction(&transaction, false);
        }
        if let Some((_, (live, quarantine))) = delete_state {
            match (live, quarantine) {
                (Some(true), None) | (None, None | Some(true)) => {}
                (Some(false), None) => {
                    // The board changed externally before deletion moved it:
                    // roll back any planned metadata updates so the surviving
                    // board keeps its placement, thread owner, and comments.
                    if self.rollback_transaction(&transaction, &states)? {
                        return Ok(());
                    }
                    return self.finish_transaction(&transaction, false);
                }
                (None, Some(false)) => {
                    // The quarantined board changed externally before unlink:
                    // restore it to its live name and roll back any planned
                    // metadata updates so it is neither stranded nor orphaned.
                    if self.rollback_transaction(&transaction, &states)? {
                        return Ok(());
                    }
                    return self.finish_transaction(&transaction, false);
                }
                _ => {
                    if self.rollback_transaction(&transaction, &states)? {
                        return Ok(());
                    }
                    self.restore_stranded_quarantines(&transaction)?;
                    return self.finish_transaction(&transaction, false);
                }
            }
            let finish_metadata = || {
                for (file, observed) in transaction.files.iter().zip(states) {
                    let observed = observed.ok_or(RECOVERY_ERROR)?;
                    if let Some(replacement) = &file.replacement {
                        if observed.state == TargetState::Planned {
                            if self.live_revision(&file.name)? != observed.live {
                                return Err(
                                    "Design metadata changed during delete recovery.".into()
                                );
                            }
                        } else {
                            self.write_recovery_file(
                                &file.name,
                                replacement.as_bytes(),
                                None,
                                &observed.live,
                            )?;
                        }
                    }
                }
                Ok(())
            };
            return self.run_transaction(transaction.clone(), finish_metadata);
        } else if self.rollback_transaction(&transaction, &states)? {
            return Ok(());
        }
        self.finish_transaction(&transaction, false)
    }

    pub(super) fn delete_board_state(&self, board: &DeleteBoard) -> Result<(Option<bool>, Option<bool>)> {
        Ok((
            self.live_delete_board(board)?,
            self.quarantined_board_matches(board)?,
        ))
    }

    pub(super) fn finish_irreversible_delete(&self, transaction: &DesignTransaction) -> Result<()> {
        let states = self.matching_targets(transaction, None);
        #[cfg(test)]
        super::super::tests::after_recovery_classification();
        for (file, observed) in transaction.files.iter().zip(states) {
            let Some(replacement) = &file.replacement else {
                continue;
            };
            let displaced = transaction.displaced.get(&file.name);
            let owned_displacement = match displaced {
                Some(displaced) => {
                    self.quarantined_file_matches(&displaced.path, displaced.key)? == Some(true)
                }
                None => false,
            };
            match observed {
                Some(observed) if observed.state == TargetState::Planned => {}
                Some(observed) => {
                    self.write_recovery_file(
                        &file.name,
                        replacement.as_bytes(),
                        None,
                        &observed.live,
                    )?;
                }
                None if owned_displacement
                    && self.live_revision(&file.name)? == LiveRevision::absent() =>
                {
                    // Publish into the empty destination without restoring its original.
                    self.write_recovery_file(
                        &file.name,
                        replacement.as_bytes(),
                        None,
                        &LiveRevision::absent(),
                    )?;
                }
                None => continue,
            }
            if let Some(displaced) = displaced.filter(|_| owned_displacement) {
                self.sync()?;
                if self.quarantined_file_matches(&displaced.path, displaced.key)? == Some(true) {
                    self.unlink_file(&displaced.path)?;
                }
            }
        }
        self.sync()?;
        self.finish_transaction(transaction, true)
    }

    pub(super) fn matching_targets(
        &self,
        transaction: &DesignTransaction,
        unpublished: Option<&str>,
    ) -> Vec<Option<ObservedTarget>> {
        transaction
            .files
            .iter()
            .map(|file| {
                let (live, _) = self.target_snapshot(&file.name, false).ok()?;
                let current = &live.revision;
                let published = file.matches_publication(&live);
                let state = if unpublished == Some(file.name.as_str())
                    || Some(current) == file.original_revision.as_ref()
                {
                    Some(TargetState::Original)
                } else if let Some(RecoveryRevision::Metadata(expected_key)) =
                    &file.original_revision
                {
                    if matches!(current, RecoveryRevision::Absent) {
                        let quarantine = file.quarantine.as_deref()?;
                        (self
                            .quarantined_file_matches(quarantine, *expected_key)
                            .ok()?
                            == Some(true))
                        .then_some(TargetState::Quarantined)
                    // Restoring from quarantine updates ctime while keeping the original inode,
                    // and explicit corrupt-file backup moves record `Metadata` even for small files.
                    } else if file.quarantine.is_some()
                        && live
                            .key
                            .is_some_and(|key| Self::metadata_key_matches(key, *expected_key))
                    {
                        Some(TargetState::Original)
                    } else if published {
                        let quarantine = file.quarantine.as_deref()?;
                        // An edited backup is a third state to preserve. A missing backup
                        // must still enter rollback, which reports the missing data and
                        // leaves the journal available for repair.
                        (self
                            .quarantined_file_matches(quarantine, *expected_key)
                            .ok()?
                            != Some(false))
                        .then_some(TargetState::Planned)
                    } else {
                        None
                    }
                } else if published {
                    Some(TargetState::Planned)
                } else {
                    None
                };
                Some(ObservedTarget {
                    state: state?,
                    live,
                })
            })
            .collect()
    }

    /// Vacate an observed destination before an exclusive publish or removal. Validate both
    /// sides of the move, since an external writer need not take PandaCode's checkout lock.
    pub(in crate::design) fn with_recovery_destination(
        &self,
        name: &str,
        expected: &LiveRevision,
        publish: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.with_guarded_destination(
            name,
            expected,
            || format!("{name} changed during design recovery."),
            publish,
        )
    }

    /// A standalone write needs the same crash protection as a multi-file transaction.
    pub(super) fn journal_displacement(&self, name: &str, displaced: DisplacedFile) -> Result<bool> {
        let mut active = self.transaction.borrow_mut();
        if let Some(journal) = active.as_mut() {
            journal.displaced.insert(name.into(), displaced);
            self.write_journal(journal, true)?;
            return Ok(false);
        }
        drop(active);
        self.persist_transaction(&DesignTransaction {
            checkout: self.recovery_key.clone(),
            design_dir: self.recovery_identity.clone(),
            checkout_token: self.checkout_token.clone(),
            delete: None,
            files: Vec::new(),
            displaced: BTreeMap::from([(name.into(), displaced)]),
        })?;
        Ok(true)
    }

    pub(in crate::design) fn with_guarded_destination(
        &self,
        name: &str,
        expected: &LiveRevision,
        changed: impl Fn() -> String,
        publish: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        if self.live_revision(name)? != *expected {
            return Err(changed());
        }
        if matches!(expected.revision, RecoveryRevision::Absent) {
            return publish();
        }

        // This name is exempt from the leftover sweep. If a newer live file blocks
        // restoration (or the process stops mid-recovery), the displaced bytes still exist.
        let displaced = format!(".recovery-conflict-{}", uuid::Uuid::new_v4().simple());
        let standalone = self.journal_displacement(
            name,
            DisplacedFile {
                path: displaced.clone(),
                key: expected.key.ok_or(RECOVERY_ERROR)?,
            },
        )?;
        let finish = || {
            if standalone {
                self.sync()?;
                self.forget_transaction()?;
            }
            Ok::<(), String>(())
        };
        recheck_live_checkout(&self.checkout_root, &self.checkout_token)?;
        self.rename_file(name, &displaced)?;
        let still_matches = || -> Result<()> {
            if expected.matches_displaced(&self.live_revision(&displaced)?) {
                Ok(())
            } else {
                Err(changed())
            }
        };
        let result = still_matches().and_then(|()| {
            #[cfg(test)]
            super::super::tests::before_recovery_publication(&displaced);
            publish()
        });
        if let Err(error) = result {
            return match self.restore_quarantined_board(&displaced, name) {
                Ok(()) => {
                    finish()?;
                    Err(error)
                }
                Err(_) => {
                    self.sync()?;
                    Err(format!("{error} Displaced file kept as {displaced}."))
                }
            };
        }
        // An editor can still be writing through an open handle after the rename.
        if let Err(error) = still_matches() {
            self.sync()?;
            return Err(format!("{error} Displaced file kept as {displaced}."));
        }
        self.unlink_file(&displaced)?;
        finish()
    }

    /// Restore the board before any metadata rollback; a vanished board completes deletion.
    pub(super) fn restore_delete_before_metadata(&self, transaction: &DesignTransaction) -> Result<bool> {
        if let Some(board) = &transaction.delete {
            if self.live_delete_board(board)?.is_none() {
                if self.quarantined_board_matches(board)?.is_some() {
                    if let Err(error) =
                        self.restore_quarantined_board(&board.quarantine, &board.name)
                    {
                        if self.delete_board_state(board)? != (None, None) {
                            return Err(error);
                        }
                    }
                }
                if self.live_delete_board(board)?.is_none() {
                    self.transaction.replace(Some(transaction.clone()));
                    self.finish_irreversible_delete(transaction)?;
                    return Ok(true);
                }
                self.sync()?;
            }
        }
        Ok(false)
    }

    pub(super) fn rollback_transaction(
        &self,
        transaction: &DesignTransaction,
        states: &[Option<ObservedTarget>],
    ) -> Result<bool> {
        use base64::Engine;
        if self.restore_delete_before_metadata(transaction)? {
            return Ok(true);
        }
        let mut failure = None;
        for (file, observed) in transaction.files.iter().zip(states).rev() {
            let Some(observed) = observed else { continue };
            if observed.state == TargetState::Original {
                continue;
            }
            let restored: Result<()> = (|| {
                if let Some(backup) = &file.original {
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(&backup.bytes)
                        .map_err(|_| RECOVERY_ERROR)?;
                    self.write_recovery_file(
                        &file.name,
                        &bytes,
                        Some(backup.modified),
                        &observed.live,
                    )?;
                } else if let Some(RecoveryRevision::Metadata(expected)) = &file.original_revision {
                    let quarantine = file.quarantine.as_deref().ok_or(RECOVERY_ERROR)?;
                    if self.quarantined_file_matches(quarantine, *expected)? != Some(true) {
                        return Err(RECOVERY_ERROR.into());
                    }
                    self.with_recovery_destination(&file.name, &observed.live, || {
                        self.restore_quarantined_board(quarantine, &file.name)
                    })?;
                } else if matches!(
                    file.original_revision,
                    Some(RecoveryRevision::Absent) | None
                ) {
                    self.with_recovery_destination(&file.name, &observed.live, || Ok(()))?;
                } else {
                    return Err(RECOVERY_ERROR.into());
                }
                Ok(())
            })();
            if let Err(error) = restored {
                // Keep the journal available to retry a failed restore, even
                // after recovering the remaining siblings.
                failure.get_or_insert(error);
            }
        }
        self.sync()?;
        failure.map_or(Ok(false), Err)
    }
}
