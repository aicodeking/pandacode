//! Restart recovery after rebuilding the trackers from 0.3.161–0.3.164.

use super::super::*;
use super::goal_index::ACTIVE_GOAL_INDEX;
use super::tests::{v38_counts, TempDir, HEALTHY};
use super::tests_goal_index::{goal_index_sql, RELEASED_GOAL_INDEX};
use super::*;
use std::path::PathBuf;

fn ids(db: &Connection, sql: &str) -> Vec<String> {
    let mut statement = db.prepare(sql).unwrap();
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap();
    let mut ids: Vec<String> = rows.collect::<rusqlite::Result<_>>().unwrap();
    ids.sort();
    ids
}

/// What 0.3.154 leaves behind: the 0.3.133–0.3.154 team status tracker and the superseded indexes.
const LEGACY_0_3_154: &str = "CREATE TABLE architect_team_status(session_id TEXT PRIMARY KEY,status);
    CREATE INDEX architect_teams_status ON architect_teams(session_id);
    CREATE INDEX turn_changes_retained ON turn_changes(created_at,id) WHERE diff_bytes>0;
    CREATE TRIGGER architect_team_status_insert AFTER INSERT ON architect_teams
      BEGIN DELETE FROM architect_team_status WHERE session_id=NEW.session_id; END;
    CREATE TRIGGER architect_team_status_update AFTER UPDATE ON architect_teams
      BEGIN DELETE FROM architect_team_status WHERE session_id IN (OLD.session_id,NEW.session_id); END;
    CREATE TRIGGER architect_team_status_delete AFTER DELETE ON architect_teams
      BEGIN DELETE FROM architect_team_status WHERE session_id=OLD.session_id; END;
    INSERT INTO architect_team_status(session_id,status) SELECT session_id,'running' FROM architect_teams;";

fn legacy_names(db: &Connection) -> Vec<String> {
    ids(db, "SELECT name FROM sqlite_master WHERE name GLOB 'architect_team_status*' OR name IN ('architect_teams_status','turn_changes_retained')")
}

/// Install the released DDL verbatim. Mixing missing and stale rows reproduces writes
/// that bypassed tracker maintenance without changing any of the trigger definitions.
fn released_database(tag: &str) -> (TempDir, PathBuf) {
    let directory = TempDir::new(tag);
    let path = directory.0.join("store.db");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&directory.0).unwrap();
    let db = &store.db;
    for id in ["active", "completed", "missing", "jsonb", "damaged"] {
        db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
            VALUES(?1,?2,?1,'claude','sonnet','auto','idle',1,1)", params![id, project.id]).unwrap();
    }
    db.execute("UPDATE sessions SET status='running' WHERE id='active'", [])
        .unwrap();
    // Damage a nested JSONB header while keeping the outer header intact. The released
    // triggers would throw on insertion, so plant the damage before installing them.
    let mut damaged: Vec<u8> = db
        .query_row(
            r#"SELECT jsonb('{"type":"tool_activity","version":1,"status":"running"}')"#,
            [],
            |r| r.get(0),
        )
        .unwrap();
    let at = damaged
        .windows(7)
        .position(|part| part == b"running")
        .unwrap();
    damaged[at - 1] = 0xff;
    assert!(db
        .query_row(
            "SELECT json_valid(?1,6) AND NOT json_valid(?1,2) AND NOT json_valid(?1,8)",
            [&damaged],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES('active','tool',?1,1,'damaged')", [&damaged]).unwrap();
    db.execute(
        "INSERT INTO subagents(session_id,id,content,updated_at) VALUES('active','damaged',?1,1)",
        [&damaged],
    )
    .unwrap();
    db.execute(
        "INSERT INTO architect_teams(session_id,content) VALUES('damaged',?1)",
        [&damaged],
    )
    .unwrap();
    for trigger in V38_TRACKER_TRIGGERS {
        db.execute_batch(&format!("DROP TRIGGER {trigger}"))
            .unwrap();
    }
    db.execute_batch(include_str!("fixtures/v0_3_164_tracker_triggers.sql"))
        .unwrap();
    db.execute_batch(&format!(
        "DROP INDEX sessions_active_goal; {RELEASED_GOAL_INDEX}"
    ))
    .unwrap();
    db.execute_batch(r#"
        INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES
          ('active','tool','{"type":"tool_activity","version":1,"status":"running"}',1,'wrong_owner'),
          ('active','tool',CAST('{"type":"tool_activity","version":1,"status":"running"}' AS BLOB),1,'missing'),
          ('active','tool',jsonb('{"type":"tool_activity","version":1,"status":"running"}'),1,'jsonb'),
          ('active','tool','{"type":"tool_activity","version":1,"status":"completed"}',1,'completed');
        INSERT INTO subagents(session_id,id,content,updated_at) VALUES
          ('active','missing','{"status":"running","tools":[{"status":"waiting"}]}',1),
          ('active','jsonb',jsonb('{"status":"running"}'),1);
        INSERT INTO architect_teams(session_id,content) VALUES
          ('active','{"status":"running","workers":[]}'),
          ('missing','{"status":"running","workers":[]}'),
          ('completed','{"status":"completed","workers":[]}'),
          ('jsonb',jsonb('{"status":"running","workers":[]}'));
        DELETE FROM running_tools WHERE message_id=(SELECT id FROM messages WHERE tool_id='missing');
        UPDATE running_tools SET session_id='completed' WHERE message_id=(SELECT id FROM messages WHERE tool_id='wrong_owner');
        INSERT INTO running_tools SELECT id,session_id FROM messages WHERE tool_id IN ('completed','damaged');
        DELETE FROM running_subagents WHERE id='missing';
        INSERT INTO running_subagents VALUES('active','damaged');
        DELETE FROM architect_team_meta WHERE session_id='missing';
        UPDATE architect_team_meta SET status='completed',skip_sync=1 WHERE session_id='active';
        UPDATE architect_team_meta SET status='running',valid_json=1 WHERE session_id IN ('completed','damaged');
    "#).unwrap();
    assert_eq!(
        v38_objects_present(db).unwrap().trackers,
        V38_TRACKER_OBJECTS - 8
    );
    (directory, path)
}

fn tools(db: &Connection) -> Vec<String> {
    ids(db, "SELECT tool_id || ':' || running_tools.session_id FROM running_tools JOIN messages ON message_id=id")
}

fn teams(db: &Connection) -> Vec<String> {
    ids(db, "SELECT session_id || ':' || COALESCE(status,'NULL') || ':' || valid_json || ':' || needs_legacy_cutoff || ':' || skip_sync FROM architect_team_meta")
}

/// Compare the actual BLOBs, including those intentionally classified inactive.
fn binary_snapshots(db: &Connection) -> Vec<String> {
    ids(db, "SELECT 'tool:' || tool_id || hex(content) FROM messages WHERE tool_id IN ('jsonb','damaged')
       UNION ALL SELECT 'sub:' || id || hex(content) FROM subagents WHERE id IN ('jsonb','damaged')
       UNION ALL SELECT 'team:' || session_id || hex(content) FROM architect_teams WHERE session_id IN ('jsonb','damaged')")
}

fn assert_recovered(store: &Store) {
    let db = &store.db;
    assert_eq!(store.restart_interrupted, 1);
    assert_eq!(
        ids(
            db,
            "SELECT id || ':' || status FROM sessions WHERE restart_interrupted=1"
        ),
        ["active:interrupted"]
    );
    assert_eq!(ids(db, "SELECT tool_id || ':' || json_extract(content,'$.status') FROM messages WHERE tool_id IN ('completed','missing','wrong_owner')"),
        ["completed:completed", "missing:failed", "wrong_owner:failed"]);
    assert_eq!(ids(db, "SELECT json_extract(content,'$.status') || ':' || json_extract(content,'$.tools[0].status') FROM subagents WHERE id='missing'"), ["stopped:failed"]);
    assert_eq!(ids(db, "SELECT session_id || ':' || json_extract(content,'$.status') FROM architect_teams WHERE session_id IN ('active','completed','missing')"),
        ["active:interrupted", "completed:completed", "missing:interrupted"]);
    assert!(tools(db).is_empty());
    assert!(ids(db, "SELECT id FROM running_subagents").is_empty());
    assert_eq!(
        teams(db),
        [
            "active:interrupted:1:0:0",
            "completed:completed:1:0:0",
            "damaged:NULL:0:0:0",
            "jsonb:NULL:0:0:0",
            "missing:interrupted:1:0:0"
        ]
    );
    assert_eq!(v38_counts(db), HEALTHY);
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
}

#[test]
fn released_trackers_are_rebuilt_from_base_rows_before_restart_recovery() {
    let (_directory, path) = released_database("released-trackers");
    let db = Connection::open(&path).unwrap();
    let original = binary_snapshots(&db);
    drop(db);

    let store = Store::open_with_before_recovery(&path, || {
        let db = Connection::open(&path).unwrap();
        assert_eq!(v38_counts(&db), HEALTHY);
        assert_eq!(goal_index_sql(&db), ACTIVE_GOAL_INDEX);
        assert_eq!(tools(&db), ["missing:active", "wrong_owner:active"]);
        assert_eq!(ids(&db, "SELECT id FROM running_subagents"), ["missing"]);
        assert_eq!(
            teams(&db),
            [
                "active:running:1:1:0",
                "completed:completed:1:1:0",
                "damaged:NULL:0:0:0",
                "jsonb:NULL:0:0:0",
                "missing:running:1:1:0"
            ]
        );
    })
    .unwrap();
    assert_recovered(&store);
    assert_eq!(binary_snapshots(&store.db), original);
}

#[test]
fn failed_released_tracker_rebuild_rolls_back_and_skips_restart_recovery() {
    let (_directory, path) = released_database("released-trackers-retry");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(LEGACY_0_3_154).unwrap();
    let old_tools = tools(&db);
    let old_children = ids(&db, "SELECT id FROM running_subagents");
    let old_teams = teams(&db);
    let original = binary_snapshots(&db);
    // Fail on the missing team's backfill, after rebuilding the other two trackers.
    db.execute_batch("CREATE TRIGGER deny_backfill BEFORE INSERT ON architect_team_meta WHEN NEW.session_id='missing'
        BEGIN SELECT RAISE(ABORT,'injected team backfill failure'); END;").unwrap();
    drop(db);
    let error = Store::open(&path)
        .err()
        .expect("core repair failure must fail the open");
    assert!(error.contains("injected team backfill failure"), "{error}");

    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    assert_eq!(
        v38_objects_present(&db).unwrap().trackers,
        V38_TRACKER_OBJECTS - 8
    );
    assert_eq!(ids(&db, "SELECT name FROM sqlite_master WHERE type='trigger' AND sql LIKE '%json_valid(NEW.content,6)%'").len(), 8);
    assert_eq!(goal_index_sql(&db), RELEASED_GOAL_INDEX);
    assert_eq!(legacy_names(&db).len(), 6);
    assert_eq!(tools(&db), old_tools);
    assert_eq!(ids(&db, "SELECT id FROM running_subagents"), old_children);
    assert_eq!(teams(&db), old_teams);
    assert_eq!(
        ids(
            &db,
            "SELECT status || ':' || restart_interrupted FROM sessions WHERE id='active'"
        ),
        ["running:0"]
    );
    assert_eq!(ids(&db, "SELECT json_extract(content,'$.status') FROM messages WHERE tool_id IN ('missing','wrong_owner')"), ["running", "running"]);
    assert_eq!(
        ids(
            &db,
            "SELECT json_extract(content,'$.status') FROM subagents WHERE id='missing'"
        ),
        ["running"]
    );
    assert_eq!(ids(&db, "SELECT json_extract(content,'$.status') FROM architect_teams WHERE session_id='active'"), ["running"]);
    db.execute_batch("DROP TRIGGER deny_backfill").unwrap();
    drop(db);

    let store = Store::open(&path).unwrap();
    assert_recovered(&store);
    assert_eq!(binary_snapshots(&store.db), original);
    assert_eq!(goal_index_sql(&store.db), ACTIVE_GOAL_INDEX);
    assert!(legacy_names(&store.db).is_empty());
}

#[test]
fn canonical_triggers_with_missing_tracker_rows_recover_active_sessions() {
    let (_directory, path) = super::tests::current_database("missing-active-trackers");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(r#"
        UPDATE sessions SET id='active',status='waiting';
        INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
            SELECT 'idle',project_id,'Idle',provider,model,mode,'idle',1,1 FROM sessions;
        INSERT INTO messages(session_id,role,content,created_at,tool_id)
            SELECT id,'tool','{"type":"tool_activity","version":1,"status":"running"}',1,'tool' FROM sessions;
        INSERT INTO subagents(session_id,id,content,updated_at)
            SELECT id,'child','{"status":"running","tools":[{"status":"waiting"}]}',1 FROM sessions;
        INSERT INTO architect_teams(session_id,content)
            SELECT id,'{"status":"waiting","workers":[{"status":"running"}]}' FROM sessions;
        DELETE FROM running_tools;
        DELETE FROM running_subagents;
        DELETE FROM architect_team_meta;
    "#).unwrap();
    assert_eq!(v38_counts(&db), HEALTHY);
    drop(db);
    for expected_count in [1, 0] {
        let store = Store::open(&path).unwrap();
        let db = &store.db;
        assert_eq!(store.restart_interrupted, expected_count);
        assert_eq!(
            ids(db, "SELECT id || ':' || status FROM sessions"),
            ["active:interrupted", "idle:idle"]
        );
        assert_eq!(
            ids(
                db,
                "SELECT session_id || ':' || json_extract(content,'$.status') FROM messages"
            ),
            ["active:failed", "idle:running"]
        );
        assert_eq!(ids(db, "SELECT session_id || ':' || json_extract(content,'$.status') || ':' || json_extract(content,'$.tools[0].status') FROM subagents"), ["active:stopped:failed", "idle:running:waiting"]);
        // The idle task's tool and subagent wait for its next turn, but its working team has no
        // tracker row: `reconcile_team_meta` restores it from the snapshot, so it is interrupted too.
        assert_eq!(ids(db, "SELECT session_id || ':' || json_extract(content,'$.status') || ':' || json_extract(content,'$.workers[0].status') || ':' || COALESCE(json_extract(content,'$.revision'),0) FROM architect_teams"), ["active:interrupted:stopped:1", "idle:interrupted:stopped:1"]);
        assert_eq!(
            ids(
                db,
                "SELECT session_id || ':' || status FROM architect_team_meta"
            ),
            ["active:interrupted", "idle:interrupted"]
        );
    }
}

#[test]
fn source_recovery_seeks_each_table_by_active_session() {
    let (store, _) = super::super::tests_sessions::empty_session();
    for (sql, table) in [
        (SETTLE_TOOLS_RESTARTING, "messages"),
        (SETTLE_SUBAGENTS_RESTARTING, "subagents"),
        (
            super::super::sql::INTERRUPT_TEAMS_RESTARTING,
            "architect_teams",
        ),
    ] {
        let plan = super::tests::query_plan(&store, sql);
        assert!(
            plan.iter().any(|line| line.starts_with("SEARCH sessions ")
                && line.contains("sessions_active_status")),
            "{plan:#?}"
        );
        assert!(
            plan.iter()
                .any(|line| line.starts_with(&format!("SEARCH {table} USING "))
                    && line.contains("(session_id=?")),
            "{plan:#?}"
        );
        for source in ["sessions", table] {
            assert!(
                !plan
                    .iter()
                    .any(|line| line.split_whitespace().take(2).eq(["SCAN", source])),
                "{plan:#?}"
            );
        }
    }
}
