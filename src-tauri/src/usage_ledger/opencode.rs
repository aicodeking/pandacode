//! OpenCode's own local database. Every assistant message records the tokens it
//! used (`tokens.input`, `tokens.cache.read`, `tokens.cache.write`,
//! `tokens.output`, `tokens.reasoning`) and the `cost` OpenCode charged for the
//! turn, so the ledger reads those rows instead of pricing the tokens again.
//! Opened read-only; only counts, model ids and costs are kept.

use super::parse::{Model, Record};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

/// One pass over the database: hourly per-model records and each session's hours.
pub(crate) struct Scan {
    pub records: Vec<Record>,
    pub spans: Vec<(i64, i64)>,
}

/// Reads the assistant messages from `since_ms` on. `None` when there is no
/// database, so OpenCode is listed as a source only when it has one.
pub(crate) fn scan_window(since_ms: i64) -> Option<Scan> {
    let dir = crate::agent_usage_providers::opencode_data_dir()?;
    read(&dir.join("opencode.db"), since_ms)
}

fn read(path: &Path, since_ms: i64) -> Option<Scan> {
    if !std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    scan(path, since_ms).ok()
}

/// A malformed message supplies neither tokens nor a session timestamp.
const VALID_ROWS: &str = "type = 'assistant' AND typeof(time_created) = 'integer' AND time_created >= ?1
    AND CASE WHEN json_valid(data) THEN json_type(data) = 'object' ELSE 0 END";

/// SQLite may return an integer or a real for a token count.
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
    let snapshot = connection.unchecked_transaction()?;
    let mut records = Vec::new();
    let mut statement = snapshot.prepare(&format!(
        "WITH valid AS (
            SELECT time_created, data,
                   CASE WHEN typeof(json_extract(data, '$.cost')) IN ('real', 'integer')
                        THEN CAST(json_extract(data, '$.cost') AS REAL) END AS cost
              FROM session_message WHERE {VALID_ROWS}
         )
         SELECT time_created / 3600000,
                CASE WHEN json_type(data, '$.model.id') = 'text' THEN json_extract(data, '$.model.id') END,
                COALESCE(SUM(json_extract(data, '$.tokens.input')), 0),
                COALESCE(SUM(json_extract(data, '$.tokens.cache.read')), 0),
                COALESCE(SUM(json_extract(data, '$.tokens.cache.write')), 0),
                COALESCE(SUM(COALESCE(json_extract(data, '$.tokens.output'), 0)
                           + COALESCE(json_extract(data, '$.tokens.reasoning'), 0)), 0),
                SUM(cost)
           FROM valid
          GROUP BY 1, 2, cost IS NOT NULL"
    ))?;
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
            logged_cost: row.get::<_, Option<f64>>(6)?.filter(|cost| cost.is_finite()).map(|cost| cost.max(0.0)),
        });
    }
    drop(rows);
    drop(statement);
    let mut spans = Vec::new();
    let mut statement = snapshot.prepare(&format!(
        "SELECT MIN(time_created) / 3600000, MAX(time_created) / 3600000
           FROM session_message WHERE {VALID_ROWS}
          GROUP BY session_id"
    ))?;
    let mut rows = statement.query([since_ms])?;
    while let Some(row) = rows.next()? {
        spans.push((row.get(0)?, row.get(1)?));
    }
    Ok(Scan { records, spans })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
        assert_eq!(result.records.len(), 2, "one row per hour and model; user messages are not counted");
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
    fn scan_keeps_unknown_and_zero_costs_and_excludes_malformed_sessions() {
        let path = database();
        let db = Connection::open(&path).unwrap();
        let insert = |session: &str, hour: i64, data: &str| {
            db.execute(
                "INSERT INTO session_message (session_id, type, time_created, data) VALUES (?1, 'assistant', ?2, ?3)",
                rusqlite::params![session, hour * 3_600_000, data],
            ).unwrap();
        };
        insert("ses_1", 3, r#"{"model":{"id":"same-model"},"tokens":{"input":8}}"#);
        insert("ses_1", 3, r#"{"model":{"id":"same-model"},"tokens":{"input":2},"cost":0.0}"#);
        insert("ses_1", 4, "{");
        insert("malformed", 5, "{");
        insert("not-an-object", 6, "[]");
        db.execute(
            "INSERT INTO session_message (session_id, type, time_created, data)
             VALUES ('invalid-time', 'assistant', 'not a timestamp', '{}')",
            [],
        ).unwrap();
        drop(db);

        let scan = scan(&path, 0).unwrap();
        let _ = std::fs::remove_file(path);
        assert_eq!(scan.spans, [(1, 3)]);
        let totals: Vec<_> = scan.records.iter().filter(|row| row.hour == 3).collect();
        assert_eq!(totals.len(), 2);
        assert!(totals.iter().any(|row| row.input == 8 && row.logged_cost.is_none()));
        assert!(totals.iter().any(|row| row.input == 2 && row.logged_cost == Some(0.0)));
    }

    #[test]
    fn a_missing_database_lists_no_opencode_source() {
        let missing = std::env::temp_dir().join("pandacode-opencode-missing.db");
        let _ = std::fs::remove_file(&missing);
        assert!(read(&missing, 0).is_none());
    }
}
