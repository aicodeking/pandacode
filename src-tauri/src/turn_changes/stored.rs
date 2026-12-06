//! Read the immutable summaries and patches saved for a turn.
use super::*;
use serde::de::DeserializeOwned;

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let json = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    serde_json::from_str(json).map_err(|e| e.to_string())
}

// Keep an unreadable payload separate from a failed database query.
fn row_json<T: DeserializeOwned>(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<T>> {
    let value = row.get_ref(0)?;
    Ok(value.as_bytes().map_err(|e| e.to_string()).and_then(decode))
}

pub fn summary(store: &Store, sid: &str, id: &str) -> Result<TurnChanges> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err("Invalid turn change selection.".into());
    }
    store
        .db
        .prepare_cached("SELECT summary FROM turn_changes WHERE id=?1 AND session_id=?2")
        .and_then(|mut query| query.query_row(params![id, sid], row_json).optional())
        .map_err(|e| e.to_string())?
        .ok_or("This change summary does not belong to this task.")?
}

pub fn detail(store: &Store, sid: &str, id: &str, path: &str) -> Result<TurnChangeDiff> {
    if !safe_relative(path) {
        return Err("Invalid turn change selection.".into());
    }
    let summary = summary(store, sid, id)?;
    let file = summary
        .files
        .iter()
        .find(|f| f.path == path)
        .ok_or("This file is not in this turn's change summary.")?;
    file_detail(store, id, file)
}

/// Both readers have already obtained the file from the owning task's summary.
pub(super) fn file_detail(store: &Store, id: &str, file: &ChangedFile) -> Result<TurnChangeDiff> {
    let stored = store
        .db
        .prepare_cached("SELECT detail FROM turn_change_files WHERE change_id=?1 AND path=?2")
        .and_then(|mut query| query.query_row(params![id, file.path], row_json).optional())
        .map_err(|e| e.to_string())?;
    let error = match stored {
        Some(Ok(diff)) => return Ok(diff),
        Some(Err(_)) => "This saved diff preview is unreadable. Its file summary is still available.",
        None => "This older diff preview was removed to keep local storage bounded. Its file summary is still available.",
    };
    Ok(TurnChangeDiff {
        path: file.path.clone(),
        old_path: file.old_path.clone(),
        patch: String::new(),
        binary: file.binary,
        truncated: true,
        error: Some(error.into()),
    })
}
