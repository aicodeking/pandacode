//! Startup recovery decisions: only whole JSON values are rewritten, retained tasks (machine
//! threads and unreadable `remote_device` values) keep their state in every pass, and the team
//! tracker is reconciled from the snapshots on each open.

use super::super::sql::{INTERRUPT_TEAMS_FALLBACK_SQL, INTERRUPT_TEAMS_SQL};
use super::super::*;
use super::tests::{current_database, query_plan};
use super::*;
use rusqlite::types::Value;
use rusqlite::OptionalExtension;

const NOTICE: &str = "\n\n[PandaCode was interrupted before this tool reported a result.]";
const RUNNING_TOOL: &str = r#"{"type":"tool_activity","version":1,"status":"running","output":"x"}"#;
const RUNNING_SUBAGENT: &str = r#"{"status":"running","tools":[{"status":"running"}]}"#;
const RUNNING_TEAM: &str = r#"{"status":"running","workers":[{"status":"running"}],"legacyPromptThroughId":0}"#;
const COMPLETED_TEAM: &str = r#"{"status":"completed","workers":[{"status":"completed"}],"legacyPromptThroughId":0}"#;

const TOOL_ROW: &str = "SELECT typeof(content),CAST(content AS BLOB) FROM messages WHERE session_id=?1 AND role='tool' ORDER BY id LIMIT 1";
const SUBAGENT_ROW: &str = "SELECT typeof(content),CAST(content AS BLOB) FROM subagents WHERE session_id=?1 ORDER BY id LIMIT 1";
const TEAM_ROW: &str = "SELECT typeof(content),CAST(content AS BLOB) FROM architect_teams WHERE session_id=?1";
const GOAL_ROW: &str = "SELECT typeof(goal_state),CAST(goal_state AS BLOB) FROM sessions WHERE id=?1";
const DEVICE_ROW: &str = "SELECT typeof(remote_device),CAST(remote_device AS BLOB) FROM sessions WHERE id=?1";

type Raw = (String, Option<Vec<u8>>);

/// Each listed value's storage class and exact bytes.
fn raw_values(db: &Connection, queries: &[(&str, &str)]) -> Vec<Raw> {
    queries
        .iter()
        .map(|(sql, key)| db.query_row(sql, [key], |row| Ok((row.get(0)?, row.get(1)?))).unwrap_or_else(|e| panic!("{sql} {key}: {e}")))
        .collect()
}

/// A task beside the fixture's first one, in `status`.
fn add_task(db: &Connection, id: &str, status: &str) {
    db.execute(
        "INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
         SELECT ?1,project_id,?1,provider,model,mode,?2,1,1 FROM sessions LIMIT 1",
        params![id, status],
    )
    .unwrap();
}

/// A running tool, a running subagent and a running team for task `id`, each saved as `value`
/// makes it.
fn add_running_rows(db: &Connection, id: &str, value: impl Fn(&str) -> Value) {
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?1,'tool',?2,1,'t')", params![id, value(RUNNING_TOOL)]).unwrap();
    db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'s',?2,1)", params![id, value(RUNNING_SUBAGENT)]).unwrap();
    db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![id, value(RUNNING_TEAM)]).unwrap();
}

fn text(json: &str) -> Value {
    Value::Text(json.to_owned())
}

fn json_at(db: &Connection, sql: &str, key: &str, path: &str) -> Option<String> {
    db.query_row(&sql.replace("PATH", path), [key], |row| row.get(0)).unwrap()
}

fn status(db: &Connection, id: &str) -> (String, i64) {
    db.query_row("SELECT status,restart_interrupted FROM sessions WHERE id=?1", [id], |row| Ok((row.get(0)?, row.get(1)?))).unwrap()
}

/// The rows a retained task keeps through recovery.
fn retained_rows(id: &str) -> [(&'static str, &str); 4] {
    [(TOOL_ROW, id), (SUBAGENT_ROW, id), (TEAM_ROW, id), (DEVICE_ROW, id)]
}

#[test]
fn restart_recovery_rewrites_only_whole_json_values() {
    let (_directory, path) = current_database("recovery-whole-values");
    let damaged: Vec<(&str, &str)>;
    let before;
    {
        let store = Store::open(&path).unwrap();
        let db = &store.db;
        for (task, blob) in [("nul-text", false), ("nul-blob", true)] {
            // Valid JSON, then a NUL and more bytes: SQLite's JSON functions see only the prefix.
            let value = move |json: &str| {
                let suffixed = format!("{json}\0tail");
                if blob { Value::Blob(suffixed.into_bytes()) } else { Value::Text(suffixed) }
            };
            add_task(db, task, "running");
            db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?1,'tool',?2,1,'t')", params![task, value(RUNNING_TOOL)]).unwrap();
            db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'s',?2,1)", params![task, value(RUNNING_SUBAGENT)]).unwrap();
            // No watermark, so both the legacy cutoff and the interruption would rewrite it.
            db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![task, value(r#"{"status":"running","workers":[]}"#)]).unwrap();
            db.execute("UPDATE sessions SET goal_state=?2 WHERE id=?1", params![task, value(r#"{"status":"active"}"#)]).unwrap();
            // An idle team that only the legacy cutoff would stamp.
            let idle = if blob { "nul-blob-idle" } else { "nul-text-idle" };
            add_task(db, idle, "idle");
            db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![idle, value(r#"{"status":"completed"}"#)]).unwrap();
        }
        // The same values whole, so every pass provably ran.
        add_task(db, "whole", "running");
        db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES('whole','tool',?1,1,'t')", [RUNNING_TOOL]).unwrap();
        db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES('whole','s',?1,1)", [RUNNING_SUBAGENT]).unwrap();
        db.execute("INSERT INTO architect_teams(session_id,content) VALUES('whole',?1)", [r#"{"status":"running","workers":[]}"#]).unwrap();
        db.execute("UPDATE sessions SET goal_state=?1 WHERE id='whole'", [r#"{"status":"active"}"#]).unwrap();
        damaged = ["nul-text", "nul-blob"]
            .into_iter()
            .flat_map(|task| [(TOOL_ROW, task), (SUBAGENT_ROW, task), (TEAM_ROW, task), (GOAL_ROW, task)])
            .chain([(TEAM_ROW, "nul-text-idle"), (TEAM_ROW, "nul-blob-idle")])
            .collect();
        before = raw_values(db, &damaged);
    }
    let store = Store::open(&path).unwrap();
    let db = &store.db;
    assert_eq!(raw_values(db, &damaged), before, "a value with a NUL byte is never rewritten");
    assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM messages WHERE session_id=?1 AND role='tool'", "whole", "$.status").as_deref(), Some("failed"));
    assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM subagents WHERE session_id=?1", "whole", "$.status").as_deref(), Some("stopped"));
    assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM architect_teams WHERE session_id=?1", "whole", "$.status").as_deref(), Some("interrupted"));
    assert!(json_at(db, "SELECT json_type(content,'PATH') FROM architect_teams WHERE session_id=?1", "whole", "$.legacyPromptThroughId").is_some());
    assert_eq!(json_at(db, "SELECT json_extract(goal_state,'PATH') FROM sessions WHERE id=?1", "whole", "$.status").as_deref(), Some("paused"));
}

/// SQLite accepts these bytes in a JSON string, even though they encode a UTF-16 surrogate.
fn invalid_utf8_snapshot(json: &str) -> Vec<u8> {
    [json.strip_suffix('}').unwrap().as_bytes(), b",\"damaged\":\"\xed\xa0\x80\"}"].concat()
}

#[test]
fn restart_recovery_preserves_invalid_utf8_snapshots() {
    for version in [SCHEMA_VERSION, SCHEMA_VERSION + 1] {
        let (_directory, path) = current_database("recovery-invalid-utf8");
        let damaged = ["bad-text", "bad-blob"]
            .into_iter()
            .flat_map(|task| [(TOOL_ROW, task), (SUBAGENT_ROW, task), (TEAM_ROW, task), (GOAL_ROW, task)])
            .chain([(TEAM_ROW, "cutoff-text"), (TEAM_ROW, "cutoff-blob"), (GOAL_ROW, "mirror")])
            .collect::<Vec<_>>();
        let before;
        {
            let store = Store::open(&path).unwrap();
            let db = &store.db;
            for (task, idle, value) in [
                ("bad-text", "cutoff-text", "CAST(?2 AS TEXT)"),
                ("bad-blob", "cutoff-blob", "?2"),
            ] {
                add_task(db, task, "running");
                add_task(db, idle, "idle");
                db.execute(&format!("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?1,'tool',{value},1,'t')"), params![task, invalid_utf8_snapshot(RUNNING_TOOL)]).unwrap();
                db.execute(&format!("INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'s',{value},1)"), params![task, invalid_utf8_snapshot(RUNNING_SUBAGENT)]).unwrap();
                db.execute(&format!("INSERT INTO architect_teams(session_id,content) VALUES(?1,{value})"), params![task, invalid_utf8_snapshot(RUNNING_TEAM)]).unwrap();
                db.execute(&format!("INSERT INTO architect_teams(session_id,content) VALUES(?1,{value})"), params![idle, invalid_utf8_snapshot(r#"{"status":"completed"}"#)]).unwrap();
                db.execute(&format!("UPDATE sessions SET goal_state={value} WHERE id=?1"), params![task, invalid_utf8_snapshot(r#"{"status":"active"}"#)]).unwrap();
            }
            // The goal pass has its own candidates, including an active goal on a retained task.
            add_task(db, "mirror", "running");
            db.execute("UPDATE sessions SET remote_device='host',remote_session='host-task',goal_state=CAST(?1 AS TEXT) WHERE id='mirror'", [invalid_utf8_snapshot(r#"{"status":"active"}"#)]).unwrap();
            db.execute("INSERT INTO machine_threads(parent_session_id,session_id,created_at) VALUES('bad-text','mirror',1)", []).unwrap();

            add_task(db, "whole", "running");
            db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES('whole','tool',?1,1,'t')", ["{type:'tool_activity',version:1,status:'running',output:'café 😀',}"]).unwrap();
            db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES('whole','s',?1,1)", ["{status:'running',tools:[],}"]).unwrap();
            db.execute("INSERT INTO architect_teams(session_id,content) VALUES('whole',?1)", ["{status:'running',workers:[],}"]).unwrap();
            db.execute("UPDATE sessions SET goal_state=?1 WHERE id='whole'", [r#"{"status":"active","objective":"café 😀"}"#]).unwrap();
            before = raw_values(db, &damaged);
            assert!(before.iter().all(|(_, bytes)| std::str::from_utf8(bytes.as_deref().unwrap()).is_err()));
            for (key, bytes) in &before {
                // Prove this fixture exercises the added guard rather than json_valid's existing guard.
                let expr = if key == "text" { "CAST(?1 AS TEXT)" } else { "?1" };
                assert!(db.query_row(&format!("SELECT json_valid({expr})"), [bytes], |row| row.get::<_, bool>(0)).unwrap());
            }
            db.pragma_update(None, "user_version", version).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let db = &store.db;
        assert_eq!(raw_values(db, &damaged), before, "schema {version}");
        assert_eq!(status(db, "mirror"), ("running".to_owned(), 0));
        assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM messages WHERE session_id=?1", "whole", "$.status").as_deref(), Some("failed"));
        assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM subagents WHERE session_id=?1", "whole", "$.status").as_deref(), Some("stopped"));
        assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM architect_teams WHERE session_id=?1", "whole", "$.status").as_deref(), Some("interrupted"));
        assert!(json_at(db, "SELECT json_type(content,'PATH') FROM architect_teams WHERE session_id=?1", "whole", "$.legacyPromptThroughId").is_some());
        assert_eq!(json_at(db, "SELECT json_extract(goal_state,'PATH') FROM sessions WHERE id=?1", "whole", "$.status").as_deref(), Some("paused"));
    }
}

#[test]
fn restart_keeps_machine_thread_children_running_in_every_pass() {
    let (_directory, path) = current_database("recovery-machine-thread");
    let before;
    {
        let store = Store::open(&path).unwrap();
        let db = &store.db;
        add_task(db, "lead", "waiting");
        add_task(db, "mirror", "running");
        db.execute("UPDATE sessions SET remote_device='host',remote_session='host-task' WHERE id='mirror'", []).unwrap();
        db.execute("INSERT INTO machine_threads(parent_session_id,session_id,created_at) VALUES('lead','mirror',1)", []).unwrap();
        add_running_rows(db, "mirror", text);
        add_task(db, "local", "running");
        add_running_rows(db, "local", text);
        before = raw_values(db, &retained_rows("mirror"));
    }
    let store = Store::open(&path).unwrap();
    let db = &store.db;
    assert_eq!(status(db, "mirror"), ("running".to_owned(), 0));
    assert_eq!(raw_values(db, &retained_rows("mirror")), before, "the host still runs the mirror's children");
    assert_eq!(status(db, "local").0, "interrupted");
    assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM subagents WHERE session_id=?1", "local", "$.status").as_deref(), Some("stopped"));

    // Each startup pass on its own, tracked and on the base tables (a newer schema's fallback).
    db.execute("UPDATE sessions SET status='running' WHERE id='local'", []).unwrap();
    add_task(db, "idle", "idle");
    for (round, tracked) in [true, false].into_iter().enumerate() {
        let tool = format!("t{round}");
        db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES('local','tool',?1,1,?2)", params![RUNNING_TOOL, tool]).unwrap();
        let subagent = format!("s{round}");
        db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES('idle',?1,?2,1)", params![subagent, RUNNING_SUBAGENT]).unwrap();
        settle_unfinished_tools(db, None, NOTICE, tracked).unwrap();
        settle_unfinished_subagents(db, None, "stopped", tracked).unwrap();
        db.execute_batch(if tracked { INTERRUPT_TEAMS_SQL } else { INTERRUPT_TEAMS_FALLBACK_SQL }).unwrap();
        assert_eq!(raw_values(db, &retained_rows("mirror")), before, "tracked={tracked}");
        let settled: String = db.query_row("SELECT json_extract(content,'$.status') FROM messages WHERE session_id='local' AND tool_id=?1", [&tool], |row| row.get(0)).unwrap();
        assert_eq!(settled, "failed", "tracked={tracked}: the tools pass ran");
        let stopped: String = db.query_row("SELECT json_extract(content,'$.status') FROM subagents WHERE session_id='idle' AND id=?1", [&subagent], |row| row.get(0)).unwrap();
        assert_eq!(stopped, "stopped", "tracked={tracked}: an idle task's subagent is still settled");
    }
}

/// Values the app cannot read as text: a BLOB, invalid UTF-8, a cut-off sequence and a surrogate.
/// (The column's TEXT affinity stores a number as text, which is readable.)
const UNREADABLE_DEVICES: [&str; 4] = ["x'686f7374'", "CAST(x'ff' AS TEXT)", "CAST(x'686f7374c3' AS TEXT)", "CAST(x'eda080' AS TEXT)"];

#[test]
fn unreadable_remote_device_keeps_task_state_through_restart() {
    let (_directory, path) = current_database("recovery-unreadable-device");
    let mut kept = Vec::new();
    let before;
    {
        let store = Store::open(&path).unwrap();
        let db = &store.db;
        for (index, device) in UNREADABLE_DEVICES.iter().enumerate() {
            // A running remote task (not a machine thread) with running children.
            let active = format!("active-{index}");
            add_task(db, &active, "running");
            db.execute(&format!("UPDATE sessions SET remote_device={device},remote_session=?2 WHERE id=?1"), params![active, format!("host-{index}")]).unwrap();
            add_running_rows(db, &active, text);
            // An unresolved remote start.
            let start = format!("start-{index}");
            add_task(db, &start, "running");
            db.execute(&format!("UPDATE sessions SET remote_device={device} WHERE id=?1"), [&start]).unwrap();
            kept.push(active);
            kept.push(start);
        }
        // Readable controls: a remote start is reset and a remote task interrupted.
        add_task(db, "start-ok", "idle");
        db.execute("UPDATE sessions SET remote_device='host' WHERE id='start-ok'", []).unwrap();
        add_task(db, "remote-ok", "running");
        db.execute("UPDATE sessions SET remote_device='host',remote_session='host-ok' WHERE id='remote-ok'", []).unwrap();
        let queries: Vec<(&str, &str)> = kept.iter().flat_map(|id| {
            if id.starts_with("active") { retained_rows(id).to_vec() } else { vec![(DEVICE_ROW, id.as_str())] }
        }).collect();
        before = raw_values(db, &queries);
    }
    let store = Store::open(&path).unwrap();
    let db = &store.db;
    let queries: Vec<(&str, &str)> = kept.iter().flat_map(|id| {
        if id.starts_with("active") { retained_rows(id).to_vec() } else { vec![(DEVICE_ROW, id.as_str())] }
    }).collect();
    assert_eq!(raw_values(db, &queries), before, "an unreadable remote_device and its task's rows are kept");
    for id in &kept {
        assert_eq!(status(db, id), ("running".to_owned(), 0), "{id}");
    }
    assert_eq!(store.restart_interrupted, 1, "only the readable remote task counts");
    assert_eq!(status(db, "remote-ok"), ("interrupted".to_owned(), 1));
    let reset: (Option<String>, i64) = db.query_row("SELECT remote_device,draft FROM sessions WHERE id='start-ok'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    assert_eq!(reset, (None, 1));
}

#[test]
fn readable_text_matches_rust_utf8_decoding() {
    let db = Connection::open_in_memory().unwrap();
    register_recovery_utf8(&db).unwrap();
    let sql = concat!("SELECT ", super::super::sql::readable_text!("v"), " FROM (SELECT CAST(?1 AS TEXT) AS v)");
    let mut statement = db.prepare(sql).unwrap();
    let mut readable = |bytes: &[u8]| -> bool { statement.query_row([bytes], |row| row.get(0)).unwrap() };
    let fixed: &[&[u8]] = &[
        b"", b"host", b"\0x", b"caf\xc3\xa9", b"\xf0\x9f\x98\x80", b"\xf4\x8f\xbf\xbf", b"\xee\x80\x80",
        b"\xff", b"\xc3", b"\xc0\xaf", b"\xe0\x80\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xf5\x80\x80\x80", b"\x80",
    ];
    let mut cases: Vec<Vec<u8>> = fixed.iter().map(|bytes| bytes.to_vec()).collect();
    // Short strings over the bytes where UTF-8's ranges change, from a fixed linear congruential sequence.
    const EDGES: [u8; 16] = [0x00, 0x41, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc1, 0xc2, 0xdf, 0xe0, 0xed, 0xf0, 0xf4];
    let mut state: u32 = 0x2545_f491;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as usize
    };
    for _ in 0..4000 {
        let length = next() % 7;
        cases.push((0..length).map(|_| { let pick = next(); if pick % 5 == 0 { pick as u8 } else { EDGES[pick % EDGES.len()] } }).collect());
    }
    for bytes in cases {
        assert_eq!(readable(&bytes), std::str::from_utf8(&bytes).is_ok(), "{bytes:02X?}");
    }
    for value in ["x'686f7374'", "7", "1.5", "NULL"] {
        let unreadable: bool = db.query_row(&format!("SELECT {} FROM (SELECT {value} AS v)", super::super::sql::readable_text!("v")), [], |row| row.get(0)).unwrap();
        assert!(!unreadable, "{value} is not text");
    }
}

#[test]
fn team_meta_is_reconciled_from_snapshots_on_every_open() {
    let (_directory, path) = current_database("recovery-team-meta");
    let completed;
    {
        let store = Store::open(&path).unwrap();
        let db = &store.db;
        // Idle parents (between turns), so only the tracker leads recovery to these teams.
        for (id, team) in [
            ("missing", RUNNING_TEAM),
            ("stale", COMPLETED_TEAM),
            ("stale-inactive", RUNNING_TEAM),
            ("midsave", RUNNING_TEAM),
        ] {
            add_task(db, id, "idle");
            db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![id, team]).unwrap();
        }
        db.execute_batch(
            "DELETE FROM architect_team_meta WHERE session_id='missing';
             UPDATE architect_team_meta SET status='running' WHERE session_id='stale';
             UPDATE architect_team_meta SET status='completed',valid_json=0,needs_legacy_cutoff=1 WHERE session_id='stale-inactive';
             UPDATE architect_team_meta SET status='completed',skip_sync=1 WHERE session_id='midsave';
             PRAGMA foreign_keys=OFF;
             INSERT INTO architect_team_meta(session_id,status) VALUES('ghost','running');
             PRAGMA foreign_keys=ON;",
        )
        .unwrap();
        completed = raw_values(db, &[(TEAM_ROW, "stale")]);
    }
    let store = Store::open(&path).unwrap();
    let db = &store.db;
    let meta = |id: &str| -> Option<(Option<String>, i64, i64, i64)> {
        db.query_row("SELECT status,valid_json,needs_legacy_cutoff,skip_sync FROM architect_team_meta WHERE session_id=?1", [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).optional().unwrap()
    };
    for id in ["missing", "stale-inactive", "midsave"] {
        assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM architect_teams WHERE session_id=?1", id, "$.status").as_deref(), Some("interrupted"), "{id}");
        assert_eq!(json_at(db, "SELECT json_extract(content,'PATH') FROM architect_teams WHERE session_id=?1", id, "$.workers[0].status").as_deref(), Some("stopped"), "{id}");
        assert_eq!(meta(id), Some((Some("interrupted".to_owned()), 1, 0, 0)), "{id}");
    }
    assert_eq!(meta("stale"), Some((Some("completed".to_owned()), 1, 0, 0)));
    assert_eq!(raw_values(db, &[(TEAM_ROW, "stale")]), completed, "a completed team is not rewritten");
    assert_eq!(meta("ghost"), None, "a tracker row without a team is removed");
    let active = crate::architect::active_team_session_ids(&store).unwrap();
    assert!(active.is_empty(), "{active:?}");
}

#[test]
fn team_meta_reconcile_reads_every_snapshot_in_one_scan() {
    let (store, _) = super::super::tests_sessions::empty_session();
    let plans = RECONCILE_TEAM_META.split(';').map(str::trim).filter(|s| !s.is_empty())
        .flat_map(|statement| query_plan(&store, statement)).collect::<Vec<_>>();
    let source_scans = plans.iter().filter(|line| line.starts_with("SCAN architect_teams")).count();
    assert_eq!(source_scans, 1, "{plans:#?}");
}
