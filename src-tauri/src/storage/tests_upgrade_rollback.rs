//! The released read-only contract and queries copied from v0.3.151 (52702085).
use super::*;

/// Stored paths canonicalized per launch lookup at most (`launch_project_at`).
const LAUNCH_CANDIDATES: usize = 64;

/// `[as given, resolved, then each one's last component after a / and after a \]`: a stored
/// path that names this folder another way (`..`, a trailing `.`) still ends in one of those.
fn launch_path_patterns(cwd: &Path, resolved: &Path) -> [String; 6] {
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let suffix = |p: &Path, separator: char| {
        p.file_name().map_or_else(
            || text(p),
            |name| format!("{separator}{}", name.to_string_lossy()),
        )
    };
    [
        text(cwd),
        text(resolved),
        suffix(cwd, '/'),
        suffix(cwd, '\\'),
        suffix(resolved, '/'),
        suffix(resolved, '\\'),
    ]
}

struct ReleasedReader {
    db: Connection,
}

impl ReleasedReader {
    fn open_read_only(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        let version: i64 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?;
        const RELEASED_SCHEMA_VERSION: i64 = 37;
        if version != RELEASED_SCHEMA_VERSION {
            return Err(format!("Database schema {version} differs from expected {RELEASED_SCHEMA_VERSION}; open PandaCode to migrate it."));
        }
        Ok(Self { db })
    }

    fn launch_session_project(&self, sid: &str) -> Result<Option<(String, String)>> {
        self.db.query_row(
            "SELECT p.id,p.path FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.id=?1",
            [sid], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(|e| e.to_string())
    }

    /// The project a launch folder belongs to: a task worktree first, then a main checkout.
    /// SQL keeps only rows whose stored path is the folder or ends in its name (as given or
    /// with links resolved), so only those few candidates are canonicalized.
    fn launch_project_at(&self, cwd: &Path) -> Result<Option<(String, String)>> {
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let wanted = canonical(cwd);
        let [exact, resolved, a, b, c, d] = launch_path_patterns(cwd, &wanted);
        let matches = |column: &str| {
            format!("({column} IN (?1,?2) OR substr({column},-length(?3))=?3 OR substr({column},-length(?4))=?4 OR substr({column},-length(?5))=?5 OR substr({column},-length(?6))=?6)")
        };
        let params = rusqlite::params![exact, resolved, a, b, c, d];
        let mut stmt = self.db.prepare(&format!("SELECT DISTINCT p.id,p.path,s.worktree_path FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.worktree_path IS NOT NULL AND {} ORDER BY s.worktree_path IN (?1,?2) DESC,p.id LIMIT {LAUNCH_CANDIDATES}", matches("s.worktree_path"))).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params, |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, path, worktree) = row.map_err(|e| e.to_string())?;
            if canonical(Path::new(&worktree)) == wanted {
                return Ok(Some((id, path)));
            }
        }
        let mut stmt = self.db.prepare(&format!("SELECT id,path FROM projects WHERE {} ORDER BY path IN (?1,?2) DESC,id LIMIT {LAUNCH_CANDIDATES}", matches("path"))).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params, |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, path) = row.map_err(|e| e.to_string())?;
            if canonical(Path::new(&path)) == wanted {
                return Ok(Some((id, path)));
            }
        }
        Ok(None)
    }

    fn prompt_activity(&self, since_ms: i64) -> Result<Vec<(i64, String, u64)>> {
        let mut statement = self
            .db
            .prepare("SELECT m.created_at/3600000,s.provider,COUNT(*) FROM messages m JOIN sessions s ON s.id=m.session_id WHERE m.role='user' AND m.created_at>=?1 GROUP BY 1,2 ORDER BY 1")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([since_ms], |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)?.max(0) as u64)))
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<_, _>>().map_err(|e| e.to_string())
    }
}

fn assert_release_reads(fixture: &TestDatabase, prompt_count: u64) {
    // The versioned folder migration is intentionally refused by the released reader.
    assert!(ReleasedReader::open_read_only(&fixture.path()).err().unwrap().contains("differs from expected 37"));
    // Still exercise the released queries against the migrated rows without changing its version.
    let reader = ReleasedReader { db: Connection::open_with_flags(
        fixture.path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ).unwrap() };
    assert_eq!(reader.prompt_activity(0).unwrap(), [(0, "codex".to_owned(), prompt_count)]);
    assert!(reader.prompt_activity(313).unwrap().is_empty());

    let project_path = fixture.0.join("project");
    let project = Some(("project".to_owned(), project_path.to_string_lossy().into_owned()));
    assert_eq!(reader.launch_session_project("lead").unwrap(), project);
    assert_eq!(reader.launch_project_at(&project_path).unwrap(), project);
    assert_eq!(reader.launch_project_at(&fixture.0.join("worktree")).unwrap(), project);
    assert_eq!(reader.launch_session_project("missing").unwrap(), None);
}

#[test]
fn released_sql_and_reupgrade_preserve_all_data_after_versioned_migration() {
    let (fixture, db) = TestDatabase::v37();
    batch(&db, CORE_ROWS);
    let project_path = fixture.0.join("project");
    let worktree = fixture.0.join("worktree");
    fs::create_dir(&project_path).unwrap();
    fs::create_dir(&worktree).unwrap();
    db.execute("UPDATE projects SET path=?1 WHERE id='project'", [project_path.to_string_lossy()]).unwrap();
    db.execute("UPDATE sessions SET worktree_path=?1 WHERE id='lead'", [worktree.to_string_lossy()]).unwrap();
    install_legacy_team_status(&db);
    drop(db);
    let store = Store::open(&fixture.path()).unwrap();
    assert!(assert_current(&store.db).is_empty());
    assert_release_reads(&fixture, 1);
    let mut before_rollback = snapshot(&store.db, false);
    drop(store);

    let old = Connection::open(fixture.path()).unwrap();
    batch(&old, "PRAGMA foreign_keys=ON");
    assert_eq!(version(&old), SCHEMA_VERSION, "released SQL must not relabel the migrated schema");
    install_legacy_team_status(&old);
    let saved_status = "SELECT status FROM architect_team_status WHERE session_id='lead'";
    assert_eq!(scalar::<String>(&old, saved_status), "idle");

    // 0.3.151's tool/subagent upserts and save_team's two statements in one savepoint.
    batch(
        &old,
        r#"
        UPDATE sessions SET status='running' WHERE id='lead';
        INSERT INTO messages(session_id,role,content,created_at,tool_id)
            VALUES ('lead','tool','{"type":"tool_activity","version":1,"status":"running","output":"rollback output"}',310,'rollback-tool')
            ON CONFLICT(session_id,tool_id) DO UPDATE SET content=excluded.content;
        INSERT INTO subagents(session_id,id,content,updated_at)
            VALUES ('lead','done-worker','{"id":"done-worker","status":"running","updatedAt":311,"summary":"Updated by 0.3.151","tools":[]}',311)
            ON CONFLICT(session_id,id) DO UPDATE SET content=excluded.content,updated_at=excluded.updated_at;
        INSERT INTO messages(session_id,role,content,created_at) VALUES('lead','user','Written by v0.3.151',312);
        SAVEPOINT team_save;
    "#,
    );
    let team = r#"{"status":"waiting","legacyPromptThroughId":6,"workers":[{"id":"worker","status":"waiting"}],"note":"Saved by 0.3.151"}"#;
    old.execute(TEAM_SAVE, params!["lead", team]).unwrap();
    old.execute(TEAM_STATUS_SAVE, params!["lead", "waiting"]).unwrap();
    batch(&old, "RELEASE team_save");

    assert_release_reads(&fixture, 2);
    assert!(integrity_and_foreign_keys(&old).is_empty());
    assert_eq!(legacy_objects(&old).len(), 4);
    assert_eq!(scalar::<String>(&old, saved_status), "waiting");
    let tracked: (i64, i64, i64) = old
        .query_row(
            "SELECT (SELECT count(*) FROM running_tools JOIN messages ON message_id=messages.id
                    WHERE running_tools.session_id='lead' AND tool_id='rollback-tool'),
                (SELECT count(*) FROM running_subagents WHERE session_id='lead' AND id='done-worker'),
                (SELECT count(*) FROM architect_team_meta WHERE session_id='lead'
                    AND status='waiting' AND valid_json=1 AND needs_legacy_cutoff=0 AND skip_sync=0)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(tracked, (1, 1, 1));

    // Verify the exact write set of the old SQL before taking its post-write baseline.
    let mut before = snapshot(&old, false);
    let inserted = before["messages"].rows[7].clone();
    let tool_content = r#"{"type":"tool_activity","version":1,"status":"running","output":"rollback output"}"#;
    assert_eq!(
        inserted,
        [
            8_i64.into(),
            "lead".to_owned().into(),
            "tool".to_owned().into(),
            tool_content.to_owned().into(),
            310_i64.into(),
            "rollback-tool".to_owned().into(),
            Value::Null,
            Value::Null,
        ]
    );
    before_rollback.get_mut("messages").unwrap().rows.push(inserted);
    let prompt = before["messages"].rows[8].clone();
    assert_eq!(&prompt[..5], &[9_i64.into(), "lead".to_owned().into(), "user".to_owned().into(), "Written by v0.3.151".to_owned().into(), 312_i64.into()]);
    before_rollback.get_mut("messages").unwrap().rows.push(prompt);
    expect(&mut before_rollback, "sqlite_sequence", "name", "messages", &[("seq", 9_i64.into())]);
    expect(&mut before_rollback, "sessions", "id", "lead", &[("last_prompt_at", 312_i64.into())]);
    expect_text(&mut before_rollback, "sessions", "id", "lead", "status", "running");
    let worker = r#"{"id":"done-worker","status":"running","updatedAt":311,"summary":"Updated by 0.3.151","tools":[]}"#;
    expect(
        &mut before_rollback,
        "subagents",
        "id",
        "done-worker",
        &[("content", worker.to_owned().into()), ("updated_at", 311_i64.into())],
    );
    expect_text(&mut before_rollback, "architect_teams", "session_id", "lead", "content", team);
    assert_eq!(before, before_rollback);
    drop(old);

    let started = now();
    let reopened = Store::open(&fixture.path()).unwrap();
    assert!(assert_current(&reopened.db).is_empty());
    assert_release_reads(&fixture, 2);
    expect_interrupted_task(&mut before, "lead");
    expect(&mut before, "messages", "tool_id", "rollback-tool", &[
        ("content", r#"{"type":"tool_activity","version":1,"status":"failed","output":"rollback output\n\n[PandaCode was interrupted before this tool reported a result.]"}"#.to_owned().into()),
    ]);
    expect_stopped_subagent(
        &mut before,
        &reopened.db,
        "done-worker",
        started,
        r#"{"id":"done-worker","status":"stopped","updatedAt":RECOVERY_TIME,"summary":"Updated by 0.3.151","tools":[]}"#,
    );
    expect(&mut before, "architect_teams", "session_id", "lead", &[
        ("content", r#"{"status":"interrupted","legacyPromptThroughId":6,"workers":[{"id":"worker","status":"stopped"}],"note":"Saved by 0.3.151","pendingTurn":null,"error":"PandaCode restarted. Resume explicitly to continue.","generation":1,"revision":1}"#.to_owned().into()),
    ]);
    assert_eq!(snapshot(&reopened.db, false), before);
    assert_eq!(
        scalar::<i64>(
            &reopened.db,
            "SELECT (SELECT count(*) FROM running_tools) +
        (SELECT count(*) FROM running_subagents)"
        ),
        0
    );
    assert_eq!(
        scalar::<String>(&reopened.db, "SELECT status FROM architect_team_meta WHERE session_id='lead'"),
        "interrupted"
    );
}

#[test]
fn migration_pragmas_can_leave_the_work_cache_unchanged() {
    let db = Connection::open_in_memory().unwrap();
    db.pragma_update(None, "cache_size", -4096).unwrap();
    let temp_store = with_migration_pragmas(&db, false, || {
        assert_eq!(scalar::<i64>(&db, "PRAGMA cache_size"), -4096);
        Ok(scalar::<i64>(&db, "PRAGMA temp_store"))
    }).unwrap();
    assert_eq!(temp_store, 1);
    assert_eq!(scalar::<i64>(&db, "PRAGMA temp_store"), 2);
    assert_eq!(scalar::<i64>(&db, "PRAGMA cache_size"), -8192);
}

#[test]
fn migration_pragmas_restore_the_sidebar_ranking_trigger() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let db = &store.db;
    super::super::sessions::rank_published_drafts(db).unwrap();
    for outcome in [Ok(()), Err("migration failed".to_owned())] {
        assert_eq!(with_migration_pragmas(db, true, || outcome.clone()), outcome);
        assert!(scalar::<bool>(db, "SELECT EXISTS(SELECT 1 FROM sqlite_temp_schema
            WHERE type='trigger' AND name='rank_published_draft')"));
    }
}

#[test]
fn json5_running_snapshots_are_tracked_and_recovered() {
    let (fixture, db) = TestDatabase::v37();
    batch(&db, "INSERT INTO projects(id,name,path) VALUES('project','Migration Lab','/work/pandacode');
        INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
        VALUES('task','project','Recover snapshots','codex','gpt-5','auto','running',1,1);");
    let child = "{id:'legacy-child',status:'running',updatedAt:1,tools:[{status:'waiting'}],}";
    let tool = "{type:'tool_activity',version:1,status:'running',output:'partial',}";
    let malformed = "{status:'running', broken";
    let insert_snapshots = |db: &Connection, child: &str, tool: &str| {
        db.execute(
            "INSERT INTO subagents(session_id,id,content,updated_at) VALUES
             ('task','legacy-child',?1,1),('task','malformed-child',?2,1)",
            params![child, malformed],
        ).unwrap();
        db.execute(
            "INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES
             ('task','tool',?1,1,'legacy-tool'),('task','tool',?2,1,'malformed-tool')",
            params![tool, malformed],
        ).unwrap();
    };
    let assert_tracked = |db: &Connection| {
        assert_eq!(strings(db, "SELECT id FROM running_subagents", []), ["legacy-child"]);
        assert_eq!(strings(db, "SELECT tool_id FROM running_tools JOIN messages ON message_id=messages.id", []), ["legacy-tool"]);
    };
    let assert_recovered = |db: &Connection| {
        assert_eq!(
            scalar::<String>(db, "SELECT json_extract(content,'$.status') FROM subagents WHERE id='legacy-child'"),
            "stopped",
        );
        assert_eq!(
            scalar::<String>(db, "SELECT json_extract(content,'$.tools[0].status') FROM subagents WHERE id='legacy-child'"),
            "failed",
        );
        assert_eq!(
            scalar::<String>(db, "SELECT json_extract(content,'$.status') FROM messages WHERE tool_id='legacy-tool'"),
            "failed",
        );
        assert_eq!(scalar::<String>(db, "SELECT content FROM subagents WHERE id='malformed-child'"), malformed);
        assert_eq!(scalar::<String>(db, "SELECT content FROM messages WHERE tool_id='malformed-tool'"), malformed);
        assert_eq!(scalar::<i64>(db, "SELECT count(*) FROM running_subagents"), 0);
        assert_eq!(scalar::<i64>(db, "SELECT count(*) FROM running_tools"), 0);
    };

    insert_snapshots(&db, child, tool);
    drop(db);
    let mut upgraded = Store::open_with_before_recovery(&fixture.path(), || {
        assert_tracked(&Connection::open(fixture.path()).unwrap());
    }).unwrap();
    assert_recovered(&upgraded.db);

    let escaped_child = "{id:'legacy-child',status:'wait\\\ning',updatedAt:1,tools:[{status:'wait\\\ning'}],}";
    let escaped_tool = r"{type:'tool_activity',version:1,status:'\x72unning',output:'partial',}";
    for (child, tool) in [(child, tool), (escaped_child, escaped_tool)] {
        batch(&upgraded.db, "UPDATE sessions SET status='running' WHERE id='task';
            DELETE FROM subagents; DELETE FROM messages;");
        insert_snapshots(&upgraded.db, child, tool);
        assert_tracked(&upgraded.db);
        drop(upgraded);
        upgraded = Store::open(&fixture.path()).unwrap();
        assert_recovered(&upgraded.db);
    }
}

#[test]
fn read_only_store_accepts_supported_and_future_versions() {
    let (fixture, db) = TestDatabase::v37();
    for schema in [37, SCHEMA_VERSION, SCHEMA_VERSION + 1] {
        db.pragma_update(None, "user_version", schema).unwrap();
        let current = Store::open_read_only(&fixture.path());
        if schema < SCHEMA_VERSION {
            assert!(current.err().unwrap().contains("open PandaCode to migrate"));
        } else {
            let reader = current.unwrap();
            assert_eq!(version(&reader.db), schema);
            assert!(!reader.trackers_usable);
        }
        assert_eq!(ReleasedReader::open_read_only(&fixture.path()).is_ok(), schema == 37);
    }
}

#[test]
fn future_schema_with_incompatible_recovery_tables_and_columns_opens_without_ddl() {
    for schema in [SCHEMA_VERSION, 38, 39] {
        let (fixture, db) = TestDatabase::v37();
        batch(&db, CORE_ROWS);
        drop(db);
        let store = Store::open(&fixture.path()).unwrap();
        batch(
            &store.db,
            "UPDATE sessions SET status='running' WHERE id='lead';
            ALTER TABLE machine_threads RENAME TO future_machine_threads;
            UPDATE sessions SET sidebar_order=NULL;",
        );
        if schema == 39 {
            batch(&store.db,
                "ALTER TABLE architect_library RENAME TO future_architect_library;
                ALTER TABLE sessions RENAME COLUMN archived TO future_archived;
                ALTER TABLE sessions RENAME COLUMN remote_session TO future_remote_session;
                ALTER TABLE sessions RENAME COLUMN goal_state TO future_goal_state;",
            );
        }
        store.db.pragma_update(None, "user_version", schema).unwrap();
        let schema_cookie: i64 = scalar(&store.db, "PRAGMA schema_version");
        drop(store);

        let result = Store::open(&fixture.path());
        if schema == SCHEMA_VERSION {
            assert!(result.err().unwrap().contains("machine_threads"));
            continue;
        }
        let reopened = result.unwrap();
        assert_eq!(reopened.restart_interrupted, 0);
        assert!(!reopened.trackers_usable);
        assert_eq!(version(&reopened.db), schema);
        assert_eq!(scalar::<i64>(&reopened.db, "PRAGMA schema_version"), schema_cookie);
        assert_eq!(scalar::<i64>(&reopened.db, "PRAGMA temp.schema_version"), 0);
        assert_eq!(scalar::<String>(&reopened.db, "SELECT status FROM sessions WHERE id='lead'"), "running");
    }
}

#[test]
fn subagent_recovery_handles_mixed_empty_null_missing_and_non_array_tools() {
    let (fixture, db) = TestDatabase::v37();
    batch(&db, "INSERT INTO projects(id,name,path) VALUES('project','Migration Lab','/work/pandacode');
        INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
        VALUES('task','project','Subagent tools edge cases','codex','gpt-5','auto','running',1,1);");
    let cases = [
        ("mixed", r#"{"id":"mixed","status":"running","updatedAt":1,"tools":["x",1,null,true,false,["nested"],{"id":"t1","status":"running"},{"id":"t2","status":"waiting"},{"id":"t3","status":"done"}]}"#),
        ("empty", r#"{"id":"empty","status":"running","updatedAt":1,"tools":[]}"#),
        ("null-tools", r#"{"id":"null-tools","status":"waiting","updatedAt":1,"tools":null}"#),
        ("missing-tools", r#"{"id":"missing-tools","status":"running","updatedAt":1}"#),
        ("object-tools", r#"{"id":"object-tools","status":"running","updatedAt":1,"tools":{"id":"t0","status":"running"}}"#),
    ];
    for (id, content) in cases {
        db.execute(
            "INSERT INTO subagents(session_id,id,content,updated_at) VALUES('task',?1,?2,1)",
            params![id, content],
        ).unwrap();
    }
    drop(db);

    let store = Store::open(&fixture.path()).unwrap();
    assert_eq!(scalar::<i64>(&store.db, "SELECT count(*) FROM running_subagents"), 0);
    let parsed = |id: &str| -> serde_json::Value {
        let raw: String = store.db.query_row(
            "SELECT content FROM subagents WHERE session_id='task' AND id=?1",
            [id],
            |row| row.get(0),
        ).unwrap();
        serde_json::from_str(&raw).unwrap()
    };
    for (id, _) in cases {
        assert_eq!(parsed(id)["status"], "stopped", "{id}");
    }
    assert_eq!(
        parsed("mixed")["tools"],
        serde_json::json!(["x", 1, null, true, false, ["nested"], {"id":"t1","status":"failed"}, {"id":"t2","status":"failed"}, {"id":"t3","status":"done"}]),
    );
    assert_eq!(parsed("empty")["tools"], serde_json::json!([]));
    assert_eq!(parsed("null-tools").get("tools"), Some(&serde_json::Value::Null));
    assert_eq!(parsed("missing-tools").get("tools"), None);
    assert_eq!(parsed("object-tools")["tools"], serde_json::json!({"id":"t0","status":"running"}));
}

#[test]
fn json5_running_team_snapshot_is_tracked_interrupted_and_unblocks_guards() {
    let (fixture, db) = TestDatabase::v37();
    batch(&db, "INSERT INTO projects(id,name,path) VALUES('project','Migration Lab','/work/pandacode');
        INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at) VALUES
          ('team-cutoff','project','JSON5 team','codex','gpt-5','auto','running',1,1),
          ('team-direct','project','JSON5 direct','codex','gpt-5','auto','waiting',1,1),
          ('team-null','project','JSON5 null workers','codex','gpt-5','auto','running',1,1),
          ('team-missing','project','JSON5 missing workers','codex','gpt-5','auto','running',1,1);
        INSERT INTO messages(session_id,role,content,created_at) VALUES('team-cutoff','user','hello',1);");
    let teams = [
        ("team-cutoff", "{status:'running',generation:1,revision:1,workers:[{id:'w1',status:'running'}]}"),
        ("team-direct", "{status:'waiting',legacyPromptThroughId:0,generation:2,revision:3,workers:[{id:'w2',status:'waiting'},{id:'w3',status:'completed'}],}"),
        ("team-null", "{status:'running',legacyPromptThroughId:0,workers:null}"),
        ("team-missing", "{status:'running',legacyPromptThroughId:0}"),
    ];
    for (sid, content) in teams {
        db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![sid, content]).unwrap();
    }
    drop(db);

    let store = Store::open_with_before_recovery(&fixture.path(), || {
        let before = Connection::open(fixture.path()).unwrap();
        let meta = |sid: &str| -> (Option<String>, i64, i64) {
            before.query_row(
                "SELECT status,valid_json,needs_legacy_cutoff FROM architect_team_meta WHERE session_id=?1",
                [sid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).unwrap()
        };
        assert_eq!(meta("team-cutoff"), (Some("running".into()), 1, 1));
        assert_eq!(meta("team-direct"), (Some("waiting".into()), 1, 0));
        assert_eq!(meta("team-null"), (Some("running".into()), 1, 0));
        assert_eq!(meta("team-missing"), (Some("running".into()), 1, 0));
    }).unwrap();

    let parsed = |sid: &str| -> serde_json::Value {
        let raw: String = store.db.query_row("SELECT content FROM architect_teams WHERE session_id=?1", [sid], |row| row.get(0)).unwrap();
        serde_json::from_str(&raw).unwrap()
    };
    let cutoff = parsed("team-cutoff");
    assert_eq!(cutoff["status"], "interrupted");
    assert_eq!(cutoff["generation"], 2);
    assert_eq!(cutoff["revision"], 2);
    assert_eq!(cutoff["legacyPromptThroughId"], 1);
    assert_eq!(cutoff["workers"], serde_json::json!([{"id":"w1","status":"stopped"}]));
    let direct = parsed("team-direct");
    assert_eq!(direct["status"], "interrupted");
    assert_eq!(direct["generation"], 3);
    assert_eq!(direct["revision"], 4);
    assert_eq!(direct["workers"], serde_json::json!([{"id":"w2","status":"stopped"},{"id":"w3","status":"completed"}]));
    assert_eq!(parsed("team-null").get("workers"), Some(&serde_json::Value::Null));
    assert_eq!(parsed("team-missing").get("workers"), None);
    for (sid, _) in teams {
        let meta: (Option<String>, i64, i64) = store.db.query_row(
            "SELECT status,valid_json,needs_legacy_cutoff FROM architect_team_meta WHERE session_id=?1",
            [sid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(meta, (Some("interrupted".into()), 1, 0), "{sid}");
    }

    let (state, _) = crate::concurrent_task_tests::test_state();
    *state.store.lock().unwrap() = store;
    drop(crate::agent_updates::reserve_install(&state).expect("recovered JSON5 teams no longer block installs"));
    let store = state.store.lock().unwrap();
    crate::remove_project_with_team_check(&store, "project").expect("recovered JSON5 teams no longer block project removal");
}

#[test]
fn corrupt_jsonb_rows_do_not_block_open_or_bypass_guards() {
    let (fixture, db) = TestDatabase::v37();
    let mut corrupt = scalar::<Vec<u8>>(&db, r#"SELECT jsonb('{"status":"running"}')"#);
    let status = corrupt.windows(b"running".len()).position(|part| part == b"running").unwrap();
    // Damage the status value's header inside the object, leaving its outer header intact.
    corrupt[status - 1] = 0xff;
    let validation: (i64, i64, i64) = db.query_row(
        "SELECT json_valid(?1,6),json_valid(?1,2),json_valid(?1,8)",
        [&corrupt],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(validation, (1, 0, 0));
    assert_eq!(
        db.query_row("SELECT json_extract(?1,'$.status')", [&corrupt], |row| row.get::<_, String>(0))
            .unwrap_err().to_string(),
        "malformed JSON",
    );

    batch(&db, r#"
        INSERT INTO projects(id,name,path) VALUES('project','Migration Lab','/work/pandacode');
        INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at) VALUES
            ('bad','project','Corrupt snapshots','codex','gpt-5','auto','running',1,1),
            ('good','project','Healthy snapshots','codex','gpt-5','auto','running',1,1);
        INSERT INTO architect_teams(session_id,content)
            VALUES('good','{status:"running",legacyPromptThroughId:0,workers:[]}');
        INSERT INTO subagents(session_id,id,content,updated_at)
            VALUES('good','child','{status:"waiting",tools:[]}',1);
        INSERT INTO messages(session_id,role,content,created_at,tool_id)
            VALUES('good','tool','{type:"tool_activity",version:1,status:"running"}',1,'tool');
    "#);
    for sql in [
        "INSERT INTO architect_teams(session_id,content) VALUES('bad',?1)",
        "INSERT INTO subagents(session_id,id,content,updated_at) VALUES('bad','child',?1,1)",
        "INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES('bad','tool',?1,1,'tool')",
    ] {
        db.execute(sql, [&corrupt]).unwrap();
    }
    drop(db);

    let store = Store::open_with_before_recovery(&fixture.path(), || {
        let db = Connection::open(fixture.path()).unwrap();
        assert_eq!(strings(&db, "SELECT session_id FROM running_tools", []), ["good"]);
        assert_eq!(strings(&db, "SELECT session_id FROM running_subagents", []), ["good"]);
        assert_eq!(strings(&db, "SELECT session_id FROM architect_team_meta WHERE valid_json=0 AND status IS NULL AND needs_legacy_cutoff=0", []), ["bad"]);
        assert_eq!(strings(&db, "SELECT session_id FROM architect_team_meta WHERE valid_json=1 AND status='running'", []), ["good"]);
    }).unwrap();
    assert!(assert_current(&store.db).is_empty());
    for (table, settled) in [("architect_teams", "interrupted"), ("subagents", "stopped"), ("messages", "failed")] {
        assert_eq!(
            scalar::<Vec<u8>>(&store.db, &format!("SELECT content FROM {table} WHERE session_id='bad'")),
            corrupt,
        );
        assert_eq!(
            scalar::<String>(&store.db, &format!("SELECT json_extract(content,'$.status') FROM {table} WHERE session_id='good'")),
            settled,
        );
    }
    assert_eq!(scalar::<i64>(&store.db, "SELECT (SELECT count(*) FROM running_tools) + (SELECT count(*) FROM running_subagents)"), 0);
    assert_eq!(store.db.execute("DELETE FROM architect_team_meta WHERE session_id='bad' AND valid_json=0", []).unwrap(), 1);
    assert_eq!(
        crate::remove_project_with_team_check(&store, "project"),
        Err("Cannot remove this project: a saved architect team snapshot is malformed JSON.".into()),
    );
    assert!(store.project("project").is_ok());

    let (state, _) = crate::concurrent_task_tests::test_state();
    *state.store.lock().unwrap() = store;
    assert_eq!(
        crate::agent_updates::reserve_install(&state).err().as_deref(),
        Some("Cannot update an agent while a saved team snapshot is malformed JSON."),
    );
}

#[test]
fn recovery_preserves_mixed_worker_entries_and_exact_numeric_tokens() {
    let (fixture, db) = TestDatabase::v37();
    batch(&db, "INSERT INTO projects(id,name,path) VALUES('project','Migration Lab','/work/pandacode');");
    let cases = [
        ("empty", Some("[]"), Some("[]")),
        ("null", Some("null"), Some("null")),
        ("missing", None, None),
        ("string", Some("'bad'"), Some(r#""bad""#)),
        ("number", Some("42"), Some("42")),
        ("object", Some("{}"), Some("{}")),
        (
            "mixed",
            Some("[{status:'running',wide:9223372036854775808},{status:'waiting'},{status:'idle'},'keep','txt',[1, 2],[1,9223372036854775808],true,false,null,9223372036854775808,18446744073709551615,0.12345678901234567890,0x2a,+.50,]"),
            Some(r#"[{"status":"SETTLED","wide":9223372036854775808},{"status":"SETTLED"},{"status":"idle"},"keep","txt",[1,2],[1,9223372036854775808],true,false,null,9223372036854775808,18446744073709551615,0.12345678901234567890,42,0.50]"#),
        ),
    ];
    for (id, input, _) in cases {
        db.execute(
            "INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at)
             VALUES(?1,'project','Recovery arrays','codex','gpt-5','auto','running',1,1)",
            [id],
        ).unwrap();
        for (table, key, insert) in [
            ("architect_teams", "workers", "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)"),
            ("subagents", "tools", "INSERT INTO subagents(session_id,id,content,updated_at) VALUES(?1,'child',?2,1)"),
        ] {
            let field = input.map_or_else(String::new, |value| format!("{key}:{value},"));
            let content = format!("{{status:'running',legacyPromptThroughId:0,{field}}}");
            db.execute(insert, params![id, content]).unwrap_or_else(|error| panic!("{table}/{id}: {error}"));
        }
    }
    drop(db);

    let store = Store::open(&fixture.path()).unwrap();
    for (table, key, outer_status, entry_status) in [
        ("architect_teams", "workers", "interrupted", "stopped"),
        ("subagents", "tools", "stopped", "failed"),
    ] {
        let select = format!("SELECT content,json_extract(content,'$.status'),content -> ?2 FROM {table} WHERE session_id=?1");
        for (id, _, expected) in cases {
            let (raw, status, field): (String, String, Option<String>) = store.db.query_row(
                &select,
                params![id, format!("$.{key}")],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).unwrap();
            assert_eq!(status, outer_status, "{table}/{id}");
            let expected = expected.map(|field| field.replace("SETTLED", entry_status));
            assert_eq!(field, expected, "{table}/{id}");
            if let Some(expected) = expected {
                assert!(raw.contains(&format!("\"{key}\":{expected}")), "{table}/{id}: {raw}");
            }
        }
    }
    assert!(assert_current(&store.db).is_empty());
}

fn tracker_triggers(db: &Connection) -> Vec<String> {
    strings(db, "SELECT sql FROM sqlite_schema WHERE type='trigger' AND
        (name GLOB 'running_tools_*' OR name GLOB 'running_subagents_*' OR name GLOB 'architect_team_meta_*')
        ORDER BY rowid", [])
}

fn install_released_tracker_triggers(db: &Connection, canonical: &[String], release: u32) {
    for trigger in V38_TRACKER_TRIGGERS {
        batch(db, &format!("DROP TRIGGER {trigger}"));
    }
    // 0.3.156–0.3.158 share the tracker definitions. The team tracker used the
    // one-argument check in those releases and switched to flag 6 by 0.3.161.
    for sql in canonical {
        let old = if release < 161 && sql.starts_with("CREATE TRIGGER architect_team_meta_") {
            sql.replace("json_valid(NEW.content,2)", "json_valid(NEW.content)")
        } else {
            sql.replace("json_valid(NEW.content,2)", "json_valid(NEW.content,6)")
        };
        batch(db, &old);
    }
    assert_eq!(tracker_triggers(db).iter().filter(|sql| sql.contains("json_valid(NEW.content,6)")).count(),
        if release < 161 { 6 } else { 8 });
}

#[test]
fn multi_version_existing_install_upgrade_and_rollback_matrix() {
    let canonical_store = Store::open(Path::new(":memory:")).unwrap();
    let canonical_triggers = tracker_triggers(&canonical_store.db);
    assert_eq!(canonical_triggers.len(), V38_TRACKER_TRIGGERS.len());
    assert_eq!(canonical_triggers.iter().filter(|sql| sql.contains("json_valid(NEW.content,2)")).count(), 8);

    // The storage sources for each range are identical across the corresponding tags.
    for release in [151, 152, 153, 154, 156, 157, 158, 161] {
        let (fixture, mut db) = TestDatabase::v37();
        if release < 156 {
            install_legacy_team_status(&db);
            assert!(tracker_triggers(&db).is_empty());
        } else {
            let tx = db.transaction().unwrap();
            super::super::upgrade_v38(&tx).unwrap();
            install_released_tracker_triggers(&tx, &canonical_triggers, release);
            tx.commit().unwrap();
        }
        let project = fixture.0.join("project");
        let worktree = fixture.0.join("worktree");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&worktree).unwrap();
        db.execute("INSERT INTO projects(id,name,path) VALUES('project','Migration Lab',?1)", [project.to_string_lossy()]).unwrap();
        db.execute(
            "INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,worktree_path)
             VALUES('lead','project','Migration matrix','codex','gpt-5','auto','idle',1,1,?1)",
            [worktree.to_string_lossy()],
        ).unwrap();
        batch(&db, r#"
            INSERT INTO messages(session_id,role,content,created_at) VALUES('lead','user','Original prompt',1);
            INSERT INTO messages(session_id,role,content,created_at,tool_id)
                VALUES('lead','tool','{"type":"tool_activity","version":1,"status":"completed"}',2,'tool');
            INSERT INTO subagents(session_id,id,content,updated_at)
                VALUES('lead','child','{"status":"completed","tools":[]}',2);
            INSERT INTO architect_teams(session_id,content)
                VALUES('lead','{"status":"idle","legacyPromptThroughId":2,"workers":[]}');
        "#);
        if release == 161 {
            // The released model audit table and requested-model write.
            batch(&db, "CREATE TABLE task_model_runs (
                turn_message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
                harness TEXT NOT NULL, requested_model TEXT NOT NULL, requested_effort TEXT, reported_model TEXT
            );
            INSERT INTO task_model_runs(turn_message_id,harness,requested_model,requested_effort)
                VALUES(1,'codex','gpt-5','high') ON CONFLICT(turn_message_id) DO NOTHING;");
        }
        let mut original = snapshot(&db, false);
        assert_eq!(version(&db), 37);
        assert!(integrity_and_foreign_keys(&db).is_empty());
        drop(db);

        let upgraded = Store::open(&fixture.path()).unwrap();
        let mut before_rollback = snapshot(&upgraded.db, false);
        if release < 161 {
            let audit = before_rollback.get("task_model_runs").unwrap();
            assert!(audit.rows.is_empty());
            original.insert("task_model_runs".into(), TableSnapshot {
                columns: audit.columns.clone(),
                rows: Vec::new(),
            });
        }
        // The folder migration adds tables, backfills project folders and adds a repo column to
        // task_links; those are migration output, so compare them from the upgraded database.
        for table in ["project_folders", "session_repos", "task_links"] {
            if let Some(snapshot) = before_rollback.get(table) {
                original.insert(table.into(), TableSnapshot { columns: snapshot.columns.clone(), rows: snapshot.rows.clone() });
            }
        }
        assert_eq!(before_rollback, original, "upgrade from 0.3.{release}");
        assert_eq!(tracker_triggers(&upgraded.db), canonical_triggers);
        assert!(assert_current(&upgraded.db).is_empty());
        assert_release_reads(&fixture, 1);
        drop(upgraded);

        let old = Connection::open(fixture.path()).unwrap();
        batch(&old, "PRAGMA foreign_keys=ON");
        if release < 156 {
            install_legacy_team_status(&old);
        } else {
            install_released_tracker_triggers(&old, &canonical_triggers, release);
        }
        assert_eq!(version(&old), SCHEMA_VERSION);
        // History append, tool/subagent upserts and the released team save.
        batch(&old, r#"
            INSERT INTO messages(session_id,role,content,created_at) VALUES('lead','user','Rollback prompt',3);
            INSERT INTO messages(session_id,role,content,created_at,tool_id)
                VALUES('lead','tool','{"type":"tool_activity","version":1,"status":"completed","output":"rollback"}',3,'tool')
                ON CONFLICT(session_id,tool_id) DO UPDATE SET content=excluded.content;
            INSERT INTO subagents(session_id,id,content,updated_at)
                VALUES('lead','child','{"status":"completed","tools":[],"summary":"rollback"}',3)
                ON CONFLICT(session_id,id) DO UPDATE SET content=excluded.content,updated_at=excluded.updated_at;
            SAVEPOINT team_save;
        "#);
        let team = r#"{"status":"idle","legacyPromptThroughId":2,"workers":[],"note":"rollback"}"#;
        if release < 156 {
            old.execute(TEAM_SAVE, params!["lead", team]).unwrap();
            old.execute(TEAM_STATUS_SAVE, params!["lead", "idle"]).unwrap();
        } else {
            old.execute("UPDATE architect_team_meta SET status=?2,valid_json=1,needs_legacy_cutoff=?3,skip_sync=1 WHERE session_id=?1",
                params!["lead", "idle", 0]).unwrap();
            old.execute(TEAM_SAVE, params!["lead", team]).unwrap();
            assert_eq!(scalar::<i64>(&old, "SELECT skip_sync FROM architect_team_meta WHERE session_id='lead'"), 0);
        }
        batch(&old, "RELEASE team_save");
        if release == 161 {
            batch(&old, "UPDATE task_model_runs SET reported_model='gpt-5.1'
                WHERE turn_message_id=1 AND reported_model IS NOT 'gpt-5.1';");
            before_rollback.get_mut("task_model_runs").unwrap().rows[0][4] = "gpt-5.1".to_owned().into();
        }
        assert_release_reads(&fixture, 2);
        assert!(integrity_and_foreign_keys(&old).is_empty());
        let rolled_back = snapshot(&old, false);
        before_rollback.get_mut("messages").unwrap().rows.push(vec![
            3_i64.into(), "lead".to_owned().into(), "user".to_owned().into(),
            "Rollback prompt".to_owned().into(), 3_i64.into(), Value::Null, Value::Null, Value::Null,
        ]);
        // The tool upsert consumes an autoincrement ID even though it updates the existing row.
        expect(&mut before_rollback, "sqlite_sequence", "name", "messages", &[("seq", 4_i64.into())]);
        expect(&mut before_rollback, "sessions", "id", "lead", &[("last_prompt_at", 3_i64.into())]);
        expect_text(&mut before_rollback, "messages", "tool_id", "tool", "content",
            r#"{"type":"tool_activity","version":1,"status":"completed","output":"rollback"}"#);
        expect(&mut before_rollback, "subagents", "id", "child", &[
            ("content", r#"{"status":"completed","tools":[],"summary":"rollback"}"#.to_owned().into()),
            ("updated_at", 3_i64.into()),
        ]);
        expect_text(&mut before_rollback, "architect_teams", "session_id", "lead", "content", team);
        assert_eq!(rolled_back, before_rollback, "rollback to 0.3.{release}");
        drop(old);

        let reopened = Store::open(&fixture.path()).unwrap();
        assert_eq!(snapshot(&reopened.db, false), rolled_back, "re-upgrade from 0.3.{release}");
        assert_eq!(tracker_triggers(&reopened.db), canonical_triggers);
        assert!(assert_current(&reopened.db).is_empty());
        assert_release_reads(&fixture, 2);
    }
}

#[test]
fn recovery_preserves_json5_numbers_that_normalize_to_infinity() {
    for schema in [37, 38] {
        let (fixture, db) = TestDatabase::v37();
        batch(&db, CORE_ROWS);
        let child = "{status:'running',tools:[0x10000000000000000,{status:'waiting'}]}";
        let team = "{status:'running',workers:[0x10000000000000000,{status:'waiting'}]}";
        assert_eq!(scalar::<String>(&db, "SELECT json('0x10000000000000000')"), "9.0e999");
        db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES('lead','overflow',?1,1)", [child]).unwrap();
        db.execute("INSERT OR REPLACE INTO architect_teams(session_id,content) VALUES('lead',?1)", [team]).unwrap();
        db.pragma_update(None, "user_version", schema).unwrap();
        drop(db);
        let store = Store::open(&fixture.path()).unwrap();
        assert_eq!(version(&store.db), schema.max(SCHEMA_VERSION));
        assert_eq!(scalar::<String>(&store.db, "SELECT content FROM subagents WHERE id='overflow'"), child);
        assert_eq!(scalar::<String>(&store.db, "SELECT content FROM architect_teams WHERE session_id='lead'"), team);
        // Exercise both per-session settlement paths too, with and without trackers.
        super::super::schema_v38::settle_unfinished_subagents(&store.db, Some("lead"), "stopped", schema == 37).unwrap();
        assert_eq!(scalar::<String>(&store.db, "SELECT content FROM subagents WHERE id='overflow'"), child);
    }
}

#[test]
fn tool_recovery_preserves_json5_numbers_that_normalize_to_infinity() {
    let unsafe_tool = "{type:'tool_activity',version:1,status:'running',input:{n:0x10000000000000000}}";
    let seed_tools = |db: &Connection| {
        db.execute(
            "INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES
                ('active','tool',?1,1,'overflow'),('active','tool',?2,1,'healthy')",
            [unsafe_tool, "{type:'tool_activity',version:1,status:'running',output:'partial',input:{n:0x10}}"],
        ).unwrap();
    };
    for schema in [37, 38] {
        for startup in [true, false] {
            let (fixture, db) = TestDatabase::v37();
            batch(&db, CORE_ROWS);
            db.pragma_update(None, "user_version", schema).unwrap();
            if startup {
                seed_tools(&db);
            }
            drop(db);
            let store = Store::open(&fixture.path()).unwrap();
            assert_eq!(version(&store.db), schema.max(SCHEMA_VERSION));
            assert_eq!(store.trackers_usable, schema <= SCHEMA_VERSION);
            if !startup {
                seed_tools(&store.db);
                store.finish_tools("active").unwrap();
            }

            assert_eq!(scalar::<String>(&store.db, "SELECT content FROM messages WHERE session_id='active' AND tool_id='overflow'"), unsafe_tool);
            assert_eq!(scalar::<String>(&store.db, "SELECT json_extract(content,'$.status') FROM messages WHERE session_id='active' AND tool_id='healthy'"), "failed");
            let output = scalar::<String>(&store.db, "SELECT json_extract(content,'$.output') FROM messages WHERE session_id='active' AND tool_id='healthy'");
            let reason = if startup { "PandaCode was interrupted" } else { "The turn ended" };
            assert!(output.starts_with(&format!("partial\n\n[{reason}")));
            if store.trackers_usable {
                assert_eq!(strings(&store.db, "SELECT m.tool_id FROM running_tools r JOIN messages m ON m.id=r.message_id WHERE r.session_id='active'", []), ["overflow"]);
            }
        }
    }
}

#[test]
fn released_0_3_164_resync_rejects_preserved_damaged_jsonb() {
    let (fixture, db) = TestDatabase::v37();
    batch(&db, CORE_ROWS);
    let mut damaged = scalar::<Vec<u8>>(&db, r#"SELECT jsonb('{"status":"running"}')"#);
    let status = damaged.windows(7).position(|part| part == b"running").unwrap();
    damaged[status - 1] = 0xff;
    db.execute("INSERT INTO subagents(session_id,id,content,updated_at) VALUES('lead','damaged',?1,1)", [&damaged]).unwrap();
    drop(db);
    let store = Store::open(&fixture.path()).unwrap();
    assert_eq!(version(&store.db), SCHEMA_VERSION);
    assert_eq!(scalar::<Vec<u8>>(&store.db, "SELECT content FROM subagents WHERE id='damaged'"), damaged);
    // Released 0.3.164 resynchronizes the subagent tracker using flag 6. That
    // superficial JSONB check accepts this damaged object; extraction then fails.
    let error = store.db.execute_batch("INSERT OR IGNORE INTO running_subagents(session_id,id)
        SELECT session_id,id FROM subagents WHERE
        (instr(content,'running')>0 OR instr(content,'waiting')>0 OR instr(content,'\\u')>0
         OR content GLOB ('*\\[x' || char(10,13,8232,8233) || ']*'))
        AND COALESCE(CASE WHEN json_valid(content,6) THEN json_extract(content,'$.status')
        IN ('running','waiting') ELSE 0 END,0)=1;").unwrap_err();
    assert_eq!(error.to_string(), "malformed JSON");
    assert_eq!(scalar::<Vec<u8>>(&store.db, "SELECT content FROM subagents WHERE id='damaged'"), damaged);
}
