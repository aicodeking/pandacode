//! Test probe that counts large arguments to the SQLite scalar functions in `COUNTED_SCALARS`.
//!
//! Each listed scalar is overridden on one connection by an
//! application-defined function of the same name (SQLite prefers those over its built-ins).
//! The override counts calls that pass a TEXT or BLOB of at least `min_len` bytes, then answers
//! with the built-in result, computed on a private in-memory connection, so behaviour is
//! unchanged. Creating a function expires every prepared statement, so cached statements,
//! triggers and index expressions are recompiled against the probe. Table-valued functions
//! such as `json_each` and `json_tree` run independently of these scalar overrides.

use rusqlite::functions::FunctionFlags;
use rusqlite::types::{Value, ValueRef};
use rusqlite::Connection;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const COUNTED_SCALARS: &[&str] = &[
    "json", "jsonb", "json_valid", "json_extract", "jsonb_extract", "json_type", "json_array_length",
    "json_error_position", "json_set", "json_insert", "json_replace", "json_remove", "json_patch",
    "json_pretty", "->", "->>",
];

pub(crate) struct JsonParseProbe {
    large_calls: Arc<AtomicUsize>,
}

impl JsonParseProbe {
    pub(crate) fn install(db: &Connection, min_len: usize) -> Self {
        let large_calls = Arc::new(AtomicUsize::new(0));
        let builtins = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
        for &name in COUNTED_SCALARS {
            let (calls, builtins) = (large_calls.clone(), builtins.clone());
            db.create_scalar_function(name, -1, flags, move |ctx| {
                let args: Vec<Value> = (0..ctx.len()).map(|i| Value::from(ctx.get_raw(i))).collect();
                if (0..ctx.len()).any(|i| is_large(ctx.get_raw(i), min_len)) {
                    calls.fetch_add(1, Ordering::SeqCst);
                }
                let sql = builtin_call(name, args.len());
                let builtins = builtins.lock().unwrap();
                builtins.query_row(&sql, rusqlite::params_from_iter(args), |row| row.get::<_, Value>(0))
            })
            .unwrap();
        }
        Self { large_calls }
    }

    /// Counted scalar calls with a large argument since the last `take`.
    pub(crate) fn take(&self) -> usize {
        self.large_calls.swap(0, Ordering::SeqCst)
    }
}

fn is_large(value: ValueRef<'_>, min_len: usize) -> bool {
    match value {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => bytes.len() >= min_len,
        _ => false,
    }
}

fn builtin_call(name: &str, args: usize) -> String {
    let placeholders: Vec<String> = (1..=args).map(|i| format!("?{i}")).collect();
    match name {
        "->" | "->>" => format!("SELECT {}", placeholders.join(&format!(" {name} "))),
        _ => format!("SELECT {name}({})", placeholders.join(",")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_walks_leave_only_the_scalar_call_in_the_probe_count() {
        let db = Connection::open_in_memory().unwrap();
        let probe = JsonParseProbe::install(&db, 4);
        let counts: (i64, i64, bool) = db.query_row(
            "SELECT (SELECT count(*) FROM json_each(?1)), (SELECT count(*) FROM json_tree(?1)), json_valid(?1)",
            ["[1,2]"],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).unwrap();
        assert_eq!(counts, (2, 3, true));
        assert_eq!(probe.take(), 1);
    }

    #[test]
    fn the_probe_counts_large_arguments_and_keeps_builtin_results() {
        let db = Connection::open_in_memory().unwrap();
        let probe = JsonParseProbe::install(&db, 16);
        let big = format!("{{\"status\":\"running\",\"pad\":\"{}\"}}", "x".repeat(32));
        let row: (i64, String, String, String) = db
            .query_row("SELECT json_valid(?1,2), json_extract(?1,'$.status'), ?1->>'$.status', json_type('{\"a\":1}','$.a')", [&big], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!(row, (1, "running".into(), "running".into(), "integer".into()));
        assert_eq!(probe.take(), 3, "three calls saw the large value; the small json_type did not");
        assert_eq!(probe.take(), 0);
    }
}
