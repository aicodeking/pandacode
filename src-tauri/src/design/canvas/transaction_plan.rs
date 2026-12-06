//! Journaled `canvas.json` writes: how an unreadable canvas is backed up or moved aside,
//! and the transaction that publishes a canvas with any dependent write.
use super::*;

#[derive(Clone, Copy)]
enum CanvasQuarantine {
    Temporary,
    KeepBackup,
}

pub(in crate::design) struct CanvasTransactionPlan {
    small_backup: Option<Vec<u8>>,
    quarantine_mode: Option<CanvasQuarantine>,
    pub(in crate::design) warning: Option<String>,
}

impl CanvasTransactionPlan {
    pub(in crate::design) fn prepare(dir: &DesignDir, mut warning: Option<String>) -> Result<Self> {
        let Some(stat) = dir.stat_file(CANVAS_FILE)? else {
            return Ok(Self {
                small_backup: None,
                quarantine_mode: None,
                warning,
            });
        };
        let earlier_backup = if let Some(warning) = &mut warning {
            let exists = dir.stat_file(CANVAS_BACKUP)?.is_some();
            if exists {
                warning.push_str(&format!(
                    ". canvas.json was replaced; the earlier backup at {DIR}/{CANVAS_BACKUP} was kept."
                ));
            }
            exists
        } else {
            false
        };
        if stat.len() > MAX_CANVAS_BACKUP {
            let warning_text = warning
                .as_mut()
                .ok_or("canvas.json is too large to replace.")?;
            let quarantine_mode = if earlier_backup {
                CanvasQuarantine::Temporary
            } else {
                warning_text.push_str(&format!(
                    ". The unreadable file was moved to {DIR}/{CANVAS_BACKUP} before canvas.json was replaced."
                ));
                CanvasQuarantine::KeepBackup
            };
            Ok(Self {
                small_backup: None,
                quarantine_mode: Some(quarantine_mode),
                warning,
            })
        } else if let Some(warning_text) = warning.as_mut().filter(|_| !earlier_backup) {
            let bytes = dir
                .read_bytes_bounded(CANVAS_FILE, MAX_CANVAS_BACKUP)?
                .ok_or("Design file disappeared.")?;
            warning_text.push_str(&format!(
                ". The unreadable file was saved to {DIR}/{CANVAS_BACKUP} before canvas.json was replaced."
            ));
            Ok(Self {
                small_backup: Some(bytes),
                quarantine_mode: None,
                warning,
            })
        } else {
            Ok(Self {
                small_backup: None,
                quarantine_mode: None,
                warning,
            })
        }
    }

    pub(in crate::design) fn push_targets<'a>(
        &'a self,
        targets: &mut Vec<TransactionTarget<'a>>,
        canvas_bytes: &'a [u8],
    ) {
        if let Some(backup_bytes) = &self.small_backup {
            targets.push(TransactionTarget::replace(CANVAS_BACKUP, backup_bytes));
        }
        let canvas_target = match self.quarantine_mode {
            Some(CanvasQuarantine::Temporary) => {
                TransactionTarget::quarantine_replace(CANVAS_FILE, canvas_bytes)
            }
            Some(CanvasQuarantine::KeepBackup) => {
                TransactionTarget::move_to_backup(CANVAS_FILE, canvas_bytes, CANVAS_BACKUP)
            }
            None => TransactionTarget::replace(CANVAS_FILE, canvas_bytes),
        };
        targets.push(canvas_target);
    }

    pub(in crate::design) fn write_files(&self, dir: &DesignDir, canvas_bytes: &[u8]) -> Result<()> {
        if let Some(backup_bytes) = &self.small_backup {
            dir.write_atomic(CANVAS_BACKUP, backup_bytes)?;
        }
        dir.write_atomic_reporting(CANVAS_FILE, canvas_bytes, None)
            .map_err(String::from)
    }
}

/// Publishes a validated canvas and runs any dependent write inside one journaled
/// `DesignTransaction`. Keeps the first corrupt backup, and restores the prior canvas if
/// publishing it or the dependent write fails or crashes.
pub(in crate::design) fn write_canvas_restoring<T>(
    dir: &DesignDir,
    bytes: &[u8],
    warning: Option<String>,
    after_write: impl FnOnce() -> Result<T>,
) -> Result<(T, Option<String>)> {
    sweep_stale_leftovers(dir);
    let plan = CanvasTransactionPlan::prepare(dir, warning)?;
    let mut targets = Vec::new();
    plan.push_targets(&mut targets, bytes);
    let transaction = dir.begin_targets_transaction(&targets)?;
    let mut result = None;
    dir.run_transaction(transaction, || {
        plan.write_files(dir, bytes)?;
        result = Some(after_write()?);
        Ok(())
    })?;
    Ok((
        result.ok_or("Canvas transaction completed without a result.")?,
        plan.warning,
    ))
}
