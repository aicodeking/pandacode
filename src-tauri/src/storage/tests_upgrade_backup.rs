//! The ignored real existing-install backup smoke test and its row-preservation checks.
use super::*;
use std::time::Instant;

fn table_counts(db: &Connection) -> BTreeMap<String, i64> {
    table_names(db)
        .into_iter()
        .map(|table| {
            let count = scalar(db, &format!("SELECT count(*) FROM {}", ident(&table)));
            (table, count)
        })
        .collect()
}

/// One column's stored value when it is TEXT: its bytes, which may hold invalid UTF-8 or a NUL.
/// NULL, a BLOB or a number read as `None`, as the app's text readers see them.
fn text_column(db: &Connection, table: &str, column: &str, rowid: i64) -> Option<Vec<u8>> {
    let sql = format!("SELECT {} FROM {} WHERE _rowid_=?1", ident(column), ident(table));
    db.query_row(&sql, [rowid], |row| {
        row.get_ref(0).map(|value| match value {
            rusqlite::types::ValueRef::Text(bytes) => Some(bytes.to_vec()),
            _ => None,
        })
    })
    .unwrap_or_default()
}

// Independently check any changes made by startup recovery against the pre-upgrade row.
fn expected_recovery(db: &Connection, table: &str, column: &str, rowid: i64, older: i64, at: i64) -> Option<Value> {
    let expression = recovery_expression(db, table, column, rowid, older)?;
    let sql = format!("SELECT {expression} FROM {} AS old WHERE _rowid_=?1 AND ?2 IS NOT NULL", ident(table));
    Some(db.query_row(&sql, params![rowid, at], |row| row.get(0)).unwrap())
}
/// The value recovery leaves in one column of the pre-upgrade row, as SQL over that row.
pub(super) fn recovery_expression(db: &Connection, table: &str, column: &str, rowid: i64, older: i64) -> Option<String> {
    let machine = if older >= 36 {
        "id NOT IN (SELECT session_id FROM machine_threads)"
    } else {
        "1"
    };
    let remote = if older >= 26 {
        format!("remote_device IS NOT NULL AND remote_session IS NULL AND {machine}")
    } else {
        "0".to_owned()
    };
    let active = if older >= 36 {
        format!("status IN ('running','waiting') AND (remote_device IS NULL OR {machine})")
    } else {
        "status IN ('running','waiting')".to_owned()
    };
    let original = ident(column);
    let conditional = |condition: &str, value: &str| format!("CASE WHEN {condition} THEN {value} ELSE {original} END");
    let expression = match (table, column) {
        ("sessions", "status") => format!("CASE WHEN {remote} THEN 'idle' WHEN {active} THEN 'interrupted' ELSE status END"),
        ("sessions", "task_stage") => format!("CASE WHEN archived=1 THEN 'completed' WHEN {active} THEN 'in_progress' ELSE task_stage END"),
        ("sessions", "completed_at") => format!(
            "CASE WHEN archived=1 AND ({active}) THEN updated_at
            WHEN archived=1 THEN coalesce(completed_at,updated_at) WHEN {active} THEN NULL ELSE completed_at END"
        ),
        ("sessions", "restart_interrupted") => conditional(&active, "1-stop_requested"),
        ("sessions", "archived") => conditional("archived=1", "0"),
        ("sessions", "remote_device") => conditional(&remote, "NULL"),
        ("sessions", "draft") => conditional(&remote, "NOT EXISTS(SELECT 1 FROM messages WHERE session_id=old.id)"),
        // Written out rather than taken from `active_goal_pred!`, so a wrong predicate fails here.
        // Recovery pauses only a whole value (UTF-8 TEXT without a NUL, checked here from the
        // stored bytes) whose status reads active from RFC 8259 text, on a task that is not
        // retained: a damaged goal and a retained task's goal are left exactly as saved.
        ("sessions", "goal_state") => {
            let text = |column: &str| text_column(db, table, column, rowid);
            let utf8 = |bytes: &[u8]| std::str::from_utf8(bytes).is_ok();
            let whole = usize::from(text("goal_state").is_some_and(|bytes| utf8(&bytes) && !bytes.contains(&0)));
            let retained = if older >= 26 {
                let machine_thread = if older >= 36 { "id IN (SELECT session_id FROM machine_threads)" } else { "0" };
                format!("remote_device IS NOT NULL AND ({} OR (status IN ('running','waiting') AND {machine_thread}))",
                    usize::from(!text("remote_device").is_some_and(|bytes| utf8(&bytes))))
            } else {
                "0".to_owned()
            };
            format!("CASE WHEN {whole} AND NOT ({retained}) AND CASE WHEN json_valid(goal_state) THEN json_extract(goal_state,'$.status') END='active'
                THEN json_set(goal_state,'$.status','paused') ELSE goal_state END")
        }
        ("messages", "content") => r#"CASE WHEN role='tool' AND tool_id IS NOT NULL
            AND session_id IN (SELECT id FROM sessions WHERE status IN ('running','waiting'))
            AND CASE WHEN json_valid(content,2) THEN json_extract(content,'$.type')='tool_activity'
            AND json_extract(content,'$.version')=1 AND json_extract(content,'$.status')='running' END
            THEN json_set(content,'$.status','failed','$.output',coalesce(json_extract(content,'$.output'),'')
                || char(10) || char(10) || '[PandaCode was interrupted before this tool reported a result.]') ELSE content END"#
            .into(),
        ("subagents", "updated_at" | "content") => {
            let value = if column == "updated_at" {
                "?2"
            } else {
                "CASE WHEN json_type(content,'$.tools')='array' THEN json_set(content,'$.status','stopped','$.updatedAt',?2,'$.tools',
                    json((SELECT json_group_array(CASE
                        WHEN type='object' AND json_extract(value,'$.status') IN ('running','waiting') THEN json(json_set(value,'$.status','failed'))
                        ELSE json(content -> fullkey) END) FROM json_each(content,'$.tools'))))
                ELSE json_set(content,'$.status','stopped','$.updatedAt',?2) END"
            };
            conditional("CASE WHEN json_valid(content,2) THEN json_extract(content,'$.status') IN ('running','waiting') END", value)
        }
        ("architect_teams", "content") => "(SELECT CASE WHEN
            CASE WHEN json_valid(stamped,2) THEN json_extract(stamped,'$.status') END IN ('running','waiting') THEN
            CASE WHEN json_type(stamped,'$.workers')='array' THEN
                json_set(stamped,'$.status','interrupted','$.pendingTurn',NULL,
                    '$.error','PandaCode restarted. Resume explicitly to continue.',
                    '$.generation',coalesce(json_extract(stamped,'$.generation'),0)+1,
                    '$.revision',coalesce(json_extract(stamped,'$.revision'),0)+1,
                    '$.workers',json((SELECT json_group_array(CASE WHEN type='object' AND json_extract(value,'$.status') IN ('running','waiting')
                        THEN json(json_set(value,'$.status','stopped')) ELSE json(stamped -> fullkey) END)
                        FROM json_each(stamped,'$.workers'))))
            ELSE json_set(stamped,'$.status','interrupted','$.pendingTurn',NULL,
                    '$.error','PandaCode restarted. Resume explicitly to continue.',
                    '$.generation',coalesce(json_extract(stamped,'$.generation'),0)+1,
                    '$.revision',coalesce(json_extract(stamped,'$.revision'),0)+1) END
            ELSE stamped END FROM (
                SELECT CASE WHEN json_valid(content,2) AND coalesce(json_type(content,'$.legacyPromptThroughId'),'null')='null'
                    THEN json_set(content,'$.legacyPromptThroughId',coalesce((SELECT max(id) FROM messages WHERE session_id=old.session_id),0))
                    ELSE content END AS stamped))"
            .into(),
        ("scheduler_settings", "content") if older < 37 => "CASE WHEN id=1 AND json_valid(content)
            THEN json_remove(content,'$.remoteSaved') ELSE content END"
            .into(),
        ("task_schedules", "saved_remotely") if older < 37 => "CASE WHEN created_by='user' OR id IN (
            SELECT j.value FROM scheduler_settings s, json_each(CASE WHEN json_valid(s.content) THEN s.content ELSE '{}' END,'$.remoteSaved') j
            WHERE s.id=1) THEN 1 ELSE saved_remotely END"
            .into(),
        _ => return None,
    };
    Some(expression)
}

// Stream from an open WAL snapshot so a multi-GB database stays bounded in memory.
pub(super) fn assert_backup_rows_preserved(before: &Connection, after: &Connection, recovery_started: Option<i64>) -> usize {
    let older = version(before);
    let mut changed = 0;
    for table in table_names(before)
        .into_iter()
        .filter(|table| recovery_started.is_none() || is_user_table(table))
    {
        let original_columns = columns(before, &table);
        let actual_columns = columns(after, &table);
        assert!(
            original_columns.iter().all(|column| actual_columns.contains(column)),
            "{table} lost a column"
        );
        let sql = select_rows(&table, &original_columns, "_rowid_,");
        let mut original_query = before.prepare(&sql).unwrap();
        let mut actual_query = after.prepare(&sql).unwrap();
        let mut original = original_query.query([]).unwrap();
        let mut actual = actual_query.query([]).unwrap();
        while let Some(old_row) = original.next().unwrap() {
            let new_row = actual.next().unwrap().unwrap_or_else(|| panic!("{table} lost rows"));
            let rowid: i64 = old_row.get(0).unwrap();
            assert!(rowid == new_row.get::<_, i64>(0).unwrap(), "{table} row identity changed");
            for (i, column) in original_columns.iter().enumerate() {
                let saved = new_row.get_ref(i + 1).unwrap();
                if old_row.get_ref(i + 1).unwrap() == saved {
                    continue;
                }
                let started = recovery_started.unwrap_or_else(|| panic!("{table}.{column} changed on reopen"));
                let at = if table == "subagents" {
                    let index = original_columns.iter().position(|col| col == "updated_at").unwrap();
                    let at: i64 = new_row.get(index + 1).unwrap();
                    assert!((started..=now()).contains(&at), "unexpected subagent recovery timestamp");
                    at
                } else {
                    started
                };
                let expected = expected_recovery(before, &table, column, rowid, older, at);
                assert!(
                    expected.as_ref().is_some_and(|value| rusqlite::types::ValueRef::from(value) == saved),
                    "unexpected change in {table}.{column}"
                );
                changed += 1;
            }
        }
        assert!(actual.next().unwrap().is_none(), "{table} gained rows");
    }
    changed
}

#[test]
#[ignore = "requires a sqlite3 online backup in pandacode-upgrade-smoke under the system temporary directory"]
fn real_existing_install_backup_smoke() {
    const INPUT_GUIDANCE: &str =
        "Set PANDACODE_UPGRADE_SMOKE_DB=/path/to/backup.sqlite3 to run this ignored existing-install smoke test";
    let path = std::env::var_os("PANDACODE_UPGRADE_SMOKE_DB")
        .filter(|path| !path.is_empty())
        .expect(INPUT_GUIDANCE);
    let path = fs::canonicalize(path).expect(INPUT_GUIDANCE);
    let metadata = fs::metadata(&path).expect(INPUT_GUIDANCE);
    assert!(metadata.is_file() && metadata.len() > 0, "{INPUT_GUIDANCE}");
    let backups = fs::canonicalize(std::env::temp_dir()).unwrap().join("pandacode-upgrade-smoke");
    assert_eq!(path.parent(), Some(backups.as_path()), "{INPUT_GUIDANCE}. Use an isolated smoke backup in {backups:?}");
    assert!(path.extension().is_some_and(|ext| ext == "sqlite3"), "{INPUT_GUIDANCE}");
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::MetadataExt::nlink(&metadata),
        1,
        "use a standalone smoke backup"
    );
    let size = || fs::metadata(&path).unwrap().len();
    // The backup has no active sidecars. Opening the copy with write access lets SQLite
    // read its WAL-mode header and create its own sidecars; snapshots below only read.
    let baseline = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .expect(INPUT_GUIDANCE);
    batch(&baseline, "PRAGMA query_only=ON; BEGIN");
    let older: i64 = baseline
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect(INPUT_GUIDANCE);
    let before = table_counts(&baseline);
    assert!(
        before.iter().any(|(table, count)| *count > 0 && table != "sqlite_sequence" && is_user_table(table)),
        "{INPUT_GUIDANCE}. The backup must contain at least one row in a user table."
    );
    let violations = integrity_and_foreign_keys(&baseline);
    println!(
        "Before: {} bytes, v{older}, integrity ok, {} foreign-key violations, {before:?}",
        size(),
        violations.len()
    );

    let recovery_started = now();
    let started = Instant::now();
    let upgraded = Store::open(&path).unwrap();
    let elapsed = started.elapsed();
    let after_violations = assert_current(&upgraded.db);
    let after = table_counts(&upgraded.db);
    println!(
        "After: {} bytes, v{}, integrity ok, {} foreign-key violations, open {elapsed:?}, {after:?}",
        size(),
        version(&upgraded.db),
        after_violations.len()
    );
    assert!(after_violations == violations, "foreign-key violations changed");
    let changed = assert_backup_rows_preserved(&baseline, &upgraded.db, Some(recovery_started));
    println!("{changed} expected startup or migration cell changes, all existing user rows preserved");
    drop(baseline);

    batch(&upgraded.db, "BEGIN");
    // Pin the pre-reopen snapshot before the second connection can change it.
    assert_eq!(version(&upgraded.db), SCHEMA_VERSION);
    let started = Instant::now();
    let reopened = Store::open(&path).unwrap();
    let elapsed = started.elapsed();
    assert!(assert_current(&reopened.db) == violations, "foreign-key violations changed on reopen");
    assert_eq!(table_counts(&reopened.db), after);
    assert_eq!(assert_backup_rows_preserved(&upgraded.db, &reopened.db, None), 0);
    let reopened_version = version(&reopened.db);
    drop(upgraded);
    drop(reopened);
    println!("Reopen: {} bytes, v{reopened_version}, integrity ok, {elapsed:?}; every row matched", size());
}
