//! Roll up immutable worker captures through the persisted team relationship.
//! The returned source IDs must be saved with the parent summary in the same transaction.
use super::*;
use std::{collections::{BinaryHeap, VecDeque}, ops::ControlFlow};

const SOURCES: usize = 200;
const INITIAL_WORKER_PAGE: i64 = 32;
const MAX_WORKER_PAGE: i64 = 2048;
// `json_valid(summary,2)` first, so a damaged worker summary is skipped instead of failing the
// parent's capture (`merge` reads only the summaries these pages return).
const WORKER_FIRST_PAGE_SQL: &str = "SELECT id, message_id FROM turn_changes
     WHERE session_id=?1 AND typeof(message_id)='integer' AND CASE WHEN json_valid(summary,2) THEN json_extract(summary,'$.attributed') END=1
     ORDER BY message_id DESC LIMIT ?2";
const WORKER_NEXT_PAGE_SQL: &str = "SELECT id, message_id FROM turn_changes
     WHERE session_id=?1 AND message_id < ?2 AND typeof(message_id)='integer' AND CASE WHEN json_valid(summary,2) THEN json_extract(summary,'$.attributed') END=1
     ORDER BY message_id DESC LIMIT ?3";

pub(super) fn merge(store: &Store, sid: &str, capture: &mut Captured) -> Result<Vec<String>> {
    // A checkout-wide legacy capture cannot become owned by mixing in scoped edits.
    if !capture.summary.attributed {
        return Ok(vec![]);
    }
    let mut summaries = store
        .db
        .prepare_cached("SELECT summary FROM turn_changes WHERE id=?1 AND session_id=?2")
        .map_err(|e| e.to_string())?;
    let mut files: BTreeMap<_, _> = capture
        .summary
        .files
        .iter()
        .cloned()
        .map(|f| (f.path.clone(), f))
        .collect();
    let mut details: BTreeMap<_, _> = capture
        .details
        .iter()
        .cloned()
        .map(|d| (d.path.clone(), d))
        .collect();
    let mut patch_bytes: usize = details.values().map(|d| d.patch.len()).sum();
    let mut remaining_summary_bytes = TURN_BYTES;
    let mut sources = Vec::new();
    visit_unmerged_sources(store, sid, |source, worker_sid| {
        let Some(source) = source else {
            capture.summary.truncated = true;
            capture.summary.error.get_or_insert_with(|| "Some saved worker change summaries were unreadable.".into());
            return Ok(ControlFlow::Continue(()));
        };
        let mut rows = summaries.query(params![source, worker_sid]).map_err(|e| e.to_string())?;
        let row = rows.next().map_err(|e| e.to_string())?.ok_or("The worker change summary is missing.")?;
        let value = row.get_ref(0).map_err(|e| e.to_string())?;
        let json = value.as_bytes().unwrap_or_default();
        // A single oversized row cannot fit even in an empty roll-up.
        if json.len() > TURN_BYTES {
            limited(&mut capture.summary);
            return Ok(ControlFlow::Continue(()));
        }
        let Ok(worker) = stored::decode::<TurnChanges>(json) else {
            capture.summary.truncated = true;
            capture.summary.error.get_or_insert_with(|| "Some saved worker change summaries were unreadable.".into());
            return Ok(ControlFlow::Continue(()));
        };
        if sources.len() == SOURCES || json.len() > remaining_summary_bytes {
            limited(&mut capture.summary);
            return Ok(ControlFlow::Break(()));
        }
        remaining_summary_bytes -= json.len();
        sources.push(source.clone());
        capture.summary.truncated |= worker.truncated;
        capture.summary.concurrent |= worker.concurrent;
        if capture.summary.error.is_none() {
            capture.summary.error = worker.error;
        }
        for mut file in worker.files {
            if !safe_relative(&file.path)
                || (!files.contains_key(&file.path) && files.len() >= CHANGE_FILES)
            {
                limited(&mut capture.summary);
                continue;
            }
            let mut previous = stored::file_detail(store, &source, &file)?;
            let current_bytes = details.get(&file.path).map_or(0, |d| d.patch.len());
            let separator = usize::from(current_bytes > 0 && !previous.patch.is_empty());
            let available = PATCH_BYTES
                .saturating_sub(current_bytes + separator)
                .min(TURN_BYTES.saturating_sub(patch_bytes + separator));
            if previous.patch.len() > available {
                truncate_patch(&mut previous.patch, available);
                previous.truncated = true;
                previous
                    .error
                    .get_or_insert_with(|| "Team diff preview reached its size limit.".into());
            }
            file.truncated |= previous.truncated;
            capture.summary.truncated |= previous.truncated;
            if let Some(current) = files.get_mut(&file.path) {
                // Sources are newest first. Retain the latest status while recording
                // cumulative edits; their patches remain separate immutable hunks.
                if current.status == "modified" {
                    if file.status == "added" {
                        current.status = "added".into();
                    } else if file.status == "renamed" {
                        current.status = "renamed".into();
                        current.old_path = file.old_path.clone();
                    }
                }
                current.additions = sum_counts(current.additions, file.additions);
                current.deletions = sum_counts(current.deletions, file.deletions);
                current.binary |= file.binary;
                current.truncated |= file.truncated;
            } else {
                files.insert(file.path.clone(), file.clone());
            }
            let previous_bytes = previous.patch.len();
            if let Some(current) = details.get_mut(&file.path) {
                if !previous.patch.is_empty() && !current.patch.is_empty() {
                    previous.patch.push('\n');
                }
                let added = previous.patch.len();
                previous.patch.push_str(&current.patch);
                current.patch = previous.patch;
                current.old_path = files[&file.path].old_path.clone();
                current.binary |= previous.binary;
                current.truncated |= previous.truncated;
                if current.error.is_none() {
                    current.error = previous.error;
                }
                patch_bytes = patch_bytes.saturating_add(added);
            } else {
                details.insert(file.path, previous);
                patch_bytes = patch_bytes.saturating_add(previous_bytes);
            }
        }
        Ok(ControlFlow::Continue(()))
    })?;
    capture.summary.files = files.into_values().collect();
    capture.summary.additions = capture
        .summary
        .files
        .iter()
        .filter_map(|f| f.additions)
        .fold(0, usize::saturating_add);
    capture.summary.deletions = capture
        .summary
        .files
        .iter()
        .filter_map(|f| f.deletions)
        .fold(0, usize::saturating_add);
    capture.details = details.into_values().collect();
    Ok(sources)
}

/// Visit unmerged captures newest first until the caller reaches its decoded source or byte limit.
fn visit_unmerged_sources(
    store: &Store, sid: &str,
    mut visit: impl FnMut(Option<String>, &str) -> Result<ControlFlow<()>>,
) -> Result<()> {
    let has_workers: bool = store
        .db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM architect_workers WHERE parent_session_id=?1)")
        .and_then(|mut q| q.query_row([sid], |r| r.get(0)))
        .map_err(|e| e.to_string())?;
    if !has_workers {
        return Ok(());
    }

    let worker_sessions = {
        let mut query = store.db.prepare_cached(
            "SELECT DISTINCT relation.session_id FROM architect_workers relation
             JOIN architect_teams team ON team.session_id=relation.parent_session_id
             JOIN json_each(CASE WHEN json_valid(team.content,2) THEN team.content END,'$.workers') worker
               ON CASE WHEN worker.type='object' THEN json_extract(worker.value,'$.sessionId') END=relation.session_id
              AND CASE WHEN worker.type='object' THEN json_extract(worker.value,'$.id') END=relation.worker_id
             WHERE relation.parent_session_id=?1
               AND CASE WHEN worker.type='object' THEN json_extract(worker.value,'$.status') END IN ('completed','failed','stopped')",
        ).map_err(|e| e.to_string())?;
        let rows = query
            .query_map([sid], |r| Ok(r.get_ref(0)?.as_str().ok().map(str::to_owned)))
            .map_err(|e| e.to_string())?;
        rows.filter_map(std::result::Result::transpose).collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    if worker_sessions.is_empty() {
        if team_snapshot_unreadable(store, sid) {
            eprintln!("Skipping the team change rollup for task {sid}: its team snapshot is unreadable.");
        }
        return Ok(());
    }

    // Message IDs are unique across workers, so each page contributes only its head.
    let mut heap = BinaryHeap::with_capacity(worker_sessions.len());
    let mut pages = Vec::with_capacity(worker_sessions.len());
    for (worker_idx, worker_sid) in worker_sessions.iter().enumerate() {
        let page = worker_page(store, worker_sid, None, INITIAL_WORKER_PAGE)?;
        if let Some((_, message_id)) = page.rows.front() {
            heap.push((*message_id, worker_idx));
        }
        pages.push(page);
    }
    let mut merged = None;
    while let Some((message_id, worker_idx)) = heap.pop() {
        let page = &mut pages[worker_idx];
        let worker_sid = &worker_sessions[worker_idx];
        let (id, _) = page
            .rows
            .pop_front()
            .expect("heap entry has a buffered source");
        let merged = match &mut merged {
            Some(merged) => merged,
            slot @ None => slot.insert(merged_sources(store, sid)?),
        };
        if !id.as_ref().is_some_and(|key| merged.contains(key.as_bytes()))
            && visit(id, worker_sid)?.is_break() {
            break;
        }
        if page.rows.is_empty() && !page.exhausted {
            // Keep the first read small and amortize fetches when walking deep history.
            let next_limit = (page.limit * 4).min(MAX_WORKER_PAGE);
            *page = worker_page(store, worker_sid, Some(message_id), next_limit)?;
        }
        if let Some((_, next_message_id)) = page.rows.front() {
            heap.push((*next_message_id, worker_idx));
        }
    }
    Ok(())
}

/// Whether the team snapshot is damaged, from the trigger-kept tracker's `valid_json` (the same
/// `json_valid(content,2)`, saved when the snapshot was written), so no snapshot is parsed. No
/// row is NULL.
const TRACKER_UNREADABLE_SQL: &str = "SELECT NOT valid_json FROM architect_team_meta WHERE session_id=?1";
/// The same from the snapshot itself; no team row reads as readable.
const SNAPSHOT_UNREADABLE_SQL: &str = "SELECT EXISTS(SELECT 1 FROM architect_teams WHERE session_id=?1 AND NOT json_valid(content,2))";

/// Whether task `sid`'s team snapshot is damaged, so the worker query above read it as having no
/// workers. Answered by the `architect_team_meta` tracker; only without a usable tracker (a newer
/// schema, the table gone) or without its row is the snapshot parsed. A failed check is logged
/// and reads as readable.
fn team_snapshot_unreadable(store: &Store, sid: &str) -> bool {
    let read = |sql: &str| -> Result<Option<bool>> {
        store
            .db
            .prepare_cached(sql)
            .and_then(|mut q| q.query_row([sid], |r| r.get(0)).optional())
            .map_err(|e| e.to_string())
    };
    crate::architect::tracker_or_snapshot(store, TRACKER_UNREADABLE_SQL, SNAPSHOT_UNREADABLE_SQL, read)
        .and_then(|tracked| match tracked {
            Some(unreadable) => Ok(unreadable),
            None => read(SNAPSHOT_UNREADABLE_SQL).map(|unreadable| unreadable.unwrap_or(false)),
        })
        .unwrap_or_else(|error| {
            eprintln!("Checking the team snapshot of task {sid}: {error}");
            false
        })
}

struct WorkerPage {
    rows: VecDeque<(Option<String>, i64)>,
    exhausted: bool,
    limit: i64,
}

fn worker_page(store: &Store, sid: &str, before: Option<i64>, limit: i64) -> Result<WorkerPage> {
    let sql = if before.is_some() {
        WORKER_NEXT_PAGE_SQL
    } else {
        WORKER_FIRST_PAGE_SQL
    };
    let mut query = store.db.prepare_cached(sql).map_err(|e| e.to_string())?;
    let rows = match before {
        Some(message_id) => query.query(params![sid, message_id, limit]),
        None => query.query(params![sid, limit]),
    }
    .map_err(|e| e.to_string())?;
    let rows = rows
        .mapped(|r| Ok((r.get::<_, String>(0).ok(), r.get(1)?)))
        .collect::<rusqlite::Result<VecDeque<_>>>()
        .map_err(|e| e.to_string())?;
    // LIMIT counts only attributed rows. A short page has no more matching history.
    let exhausted = rows.len() < limit as usize;
    Ok(WorkerPage { rows, exhausted, limit })
}

fn merged_sources(store: &Store, sid: &str) -> Result<std::collections::HashSet<Vec<u8>>> {
    // Apply the ID column's text affinity, then read the bytes to preserve lone surrogates. A
    // damaged parent summary lists no sources rather than failing every later capture.
    let mut query = store
        .db
        .prepare_cached(
            "SELECT CAST(CAST(source.value AS TEXT) AS BLOB)
             FROM turn_changes parent, json_each(CASE WHEN json_valid(parent.summary,2) THEN parent.summary END,'$.teamSources') source
             WHERE parent.session_id=?1 AND source.value IS NOT NULL",
        )
        .map_err(|e| e.to_string())?;
    let rows = query
        .query_map([sid], |r| r.get::<_, Vec<u8>>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

fn sum_counts(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    a.zip(b).map(|(a, b)| a.saturating_add(b))
}

fn limited(summary: &mut TurnChanges) {
    summary.truncated = true;
    summary
        .error
        .get_or_insert_with(|| "Some team changes exceeded this turn's preview limit.".into());
}

fn truncate_patch(patch: &mut String, limit: usize) {
    let mut end = limit.min(patch.len());
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    patch.truncate(end);
}

#[cfg(test)]
mod tests_damaged;
#[cfg(test)]
mod tests;
