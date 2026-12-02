//! OpenCode's own local database. Every assistant message records the tokens it
//! used (`tokens.input`, `tokens.cache.read`, `tokens.cache.write`,
//! `tokens.output`, `tokens.reasoning`) and the `cost` OpenCode charged for the
//! turn, so the ledger reads those rows instead of pricing the tokens again.
//! Opened read-only; only counts, model ids and costs are kept.

use super::parse::{Model, Record};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One pass over the database: hourly per-model records and each session's hours.
#[derive(Default)]
pub(crate) struct Scan {
    pub records: Vec<Record>,
    pub spans: Vec<(i64, i64)>,
}

/// `<OpenCode data dir>/opencode.db`, where OpenCode 2.x keeps sessions and the
/// credentials the usage API also reads.
pub(crate) fn database_path() -> Option<PathBuf> {
    crate::agent_usage_providers::opencode_data_dir().map(|dir| dir.join("opencode.db"))
}

/// Reads the assistant messages from `since_ms` on. `None` when there is no
/// database, so OpenCode is listed as a source only when it has one.
pub(crate) fn scan_window(since_ms: i64) -> Option<Scan> {
    read(&database_path()?, since_ms)
}

fn read(path: &Path, since_ms: i64) -> Option<Scan> {
    if !std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    scan(path, since_ms).ok()
}

/// `json_extract` returns integers for counts and a real for `cost`; reading both
/// as `f64` keeps a stored `0.0` cost distinct from a missing one.
fn count(row: &rusqlite::Row, index: usize) -> rusqlite::Result<u64> {
    let value: f64 = row.get(index)?;
    Ok(value.max(0.0) as u64)
}

fn scan(path: &Path, since_ms: i64) -> rusqlite::Result<Scan> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::from_millis(500))?;
    let mut records = Vec::new();
    let mut statement = connection.prepare(
        "SELECT time_created / 3600000, json_extract(data, '$.model.id'),
                COALESCE(SUM(json_extract(data, '$.tokens.input')), 0),
                COALESCE(SUM(json_extract(data, '$.tokens.cache.read')), 0),
                COALESCE(SUM(json_extract(data, '$.tokens.cache.write')), 0),
                COALESCE(SUM(COALESCE(json_extract(data, '$.tokens.output'), 0)
                           + COALESCE(json_extract(data, '$.tokens.reasoning'), 0)), 0),
                COALESCE(SUM(json_extract(data, '$.cost')), 0)
           FROM session_message
          WHERE type = 'assistant' AND json_valid(data) AND time_created >= ?1
          GROUP BY 1, 2",
    )?;
    let mut rows = statement.query([since_ms])?;
    while let Some(row) = rows.next()? {
        let model: Option<String> = row.get(1)?;
        records.push(Record {
            key: None,
            hour: row.get(0)?,
            model: Model::from(model.as_deref().filter(|name| !name.is_empty()).unwrap_or("unknown")),
            class: 0,
            input: count(row, 2)?,
            cache_read: count(row, 3)?,
            cache_write: count(row, 4)?,
            cache_write_1h: 0,
            output: count(row, 5)?,
            logged_cost: Some(row.get::<_, f64>(6)?.max(0.0)),
        });
    }
    drop(rows);
    drop(statement);
    let mut spans = Vec::new();
    let mut statement = connection.prepare(
        "SELECT MIN(time_created) / 3600000, MAX(time_created) / 3600000
           FROM session_message
          WHERE type = 'assistant' AND time_created >= ?1
          GROUP BY session_id",
    )?;
    let mut rows = statement.query([since_ms])?;
    while let Some(row) = rows.next()? {
        spans.push((row.get(0)?, row.get(1)?));
    }
    Ok(Scan { records, spans })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OpenCode 2.x's shape: one session whose assistant messages span two hours.
    fn database() -> PathBuf {
        let path = std::env::temp_dir().join(format!("pandacode-opencode-{}.db", uuid::Uuid::new_v4()));
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);",
        )
        .unwrap();
        let insert = |kind: &str, at: i64, data: serde_json::Value| {
            db.execute(
                "INSERT INTO session_message (id, session_id, type, time_created, time_updated, data) VALUES (?, 'ses_1', ?, ?, ?, ?)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), kind, at, at, data.to_string()],
            )
            .unwrap();
        };
        let message = |model: &str, input: u64, read: u64, write: u64, output: u64, reasoning: u64, cost: f64| {
            serde_json::json!({
                "model": { "id": model, "providerID": "opencode", "variant": "default" },
                "tokens": { "input": input, "output": output, "reasoning": reasoning, "cache": { "read": read, "write": write } },
                "cost": cost,
            })
        };
        insert("assistant", 3_600_000, message("big-pickle", 100, 4_000, 50, 20, 5, 0.0));
        insert("assistant", 3_660_000, message("big-pickle", 10, 400, 0, 2, 1, 0.25));
        insert("assistant", 7_200_000, message("other-model", 1, 2, 3, 4, 0, 1.5));
        insert("user", 7_200_000, serde_json::json!({ "text": "hi" }));
        path
    }

    #[test]
    fn scan_sums_tokens_cost_and_reasoning_per_hour_and_model() {
        let path = database();
        let result = scan(&path, 0).unwrap();
        assert_eq!(result.records.len(), 3, "user messages are not counted");
        let first = result.records.iter().find(|record| record.hour == 1).unwrap();
        assert_eq!(first.model.as_str(), "big-pickle");
        assert_eq!((first.input, first.cache_read, first.cache_write, first.output), (110, 4_400, 50, 28));
        assert_eq!(first.logged_cost, Some(0.25));
        let second = result.records.iter().find(|record| record.hour == 2).unwrap();
        assert_eq!((second.model.as_str(), second.logged_cost), ("other-model", Some(1.5)));
        assert_eq!(result.spans, vec![(1, 2)]);
        let recent = scan(&path, 2 * 3_600_000).unwrap();
        assert_eq!(recent.records.len(), 1, "older messages stay out of the window");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_missing_database_lists_no_opencode_source() {
        let missing = std::env::temp_dir().join("pandacode-opencode-missing.db");
        let _ = std::fs::remove_file(&missing);
        assert!(read(&missing, 0).is_none());
    }
}
