use super::*;

fn config() -> TeamConfig {
    serde_json::from_value(serde_json::json!({"workers": [], "maxParallel": 1, "maxRounds": 1, "maxAssignments": 1, "workspace": "shared", "summaryLimit": 100})).unwrap()
}

fn team_meta_triggers(db: &rusqlite::Connection) -> Vec<String> {
    let mut query = db.prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND name IN ('architect_team_meta_insert','architect_team_meta_update_clear','architect_team_meta_update_sync') ORDER BY name").unwrap();
    query.query_map([], |row| row.get(0)).unwrap().collect::<std::result::Result<_, _>>().unwrap()
}

#[test]
fn write_snapshot_does_not_drop_triggers_rebuilt_by_another_connection() {
    let directory = std::env::temp_dir().join(format!("pandacode-team-heal-race-{}", storage::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("store.sqlite");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&directory).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "completed".into();
    save(&store, &mut team).unwrap();
    assert!(store.team_meta_usable());
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();

    team.status = "waiting".into();
    let content = serde_json::to_string(&team).unwrap();
    // Split the save at the failure so startup repair can commit before recovery begins.
    let error = try_tracked_save(&store.db, &team, &content).unwrap_err();
    assert!(team_meta_table_missing(&error), "{error}");
    let rebuilt = Store::open(&path).unwrap();
    assert_eq!(team_meta_triggers(&rebuilt.db), storage::TEAM_META_TRIGGERS);
    recover_missing_team_meta(&store, &team, &content, &error).unwrap();

    assert!(store.team_meta_usable());
    assert_eq!(team_meta_triggers(&rebuilt.db), storage::TEAM_META_TRIGGERS);
    let tracked: (String, i64) = rebuilt.db.query_row(
        "SELECT status,skip_sync FROM architect_team_meta WHERE session_id=?1",
        [&sid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(tracked, ("waiting".into(), 0));
    assert_eq!(load(&rebuilt, &sid).unwrap().unwrap().status, "waiting");
    drop(rebuilt);
    drop(store);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn write_snapshot_never_drops_persistent_triggers_on_newer_schema() {
    let directory = std::env::temp_dir().join(format!("pandacode-team-heal-v39-{}", storage::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("store.sqlite");
    let original = Store::open(&path).unwrap();
    let project = original.add_project(&directory).unwrap();
    let sid = original.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "completed".into();
    save(&original, &mut team).unwrap();
    let triggers = team_meta_triggers(&original.db);
    assert_eq!(triggers, storage::TEAM_META_TRIGGERS);
    original.db.execute_batch("PRAGMA user_version=39; DROP TABLE architect_team_meta;").unwrap();

    let reopened = Store::open(&path).unwrap();
    assert!(!reopened.team_meta_usable());
    assert!(original.team_meta_usable());
    team.status = "waiting".into();
    let content = serde_json::to_string(&team).unwrap();
    // Also cover a connection that cached tracker support before the version changed.
    for store in [&reopened, &original] {
        let error = write_snapshot(store, &team, &content).unwrap_err();
        assert!(team_meta_table_missing(&error), "{error}");
        assert_eq!(team_meta_triggers(&store.db), triggers);
        assert_eq!(load(store, &sid).unwrap().unwrap().status, "completed");
    }
    drop(reopened);
    drop(original);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn json5_active_team_status_matches_across_tracker_and_fallback() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let content = "{status:'running',updatedAt:1,workers:[]}";
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![sid, content]).unwrap();

    let assert_active = || {
        assert!(is_active(&store, &sid));
        assert!(active_team_session_ids(&store).unwrap().contains(&sid));
        assert_eq!(runnable_team_rows_in(&store).unwrap(), vec![(sid.clone(), content.to_owned())]);
    };
    assert!(store.team_meta_usable());
    assert_active();
    store.disable_team_trackers();
    assert_active();
}

#[test]
fn a_team_save_heals_a_dropped_tracker_table() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    assert!(store.team_meta_usable());
    assert_eq!(team_meta_triggers(&store.db).len(), 3, "the three triggers start out attached");

    // Another build on the same data folder ran its repair: the table is gone while its
    // triggers on architect_teams stay behind, so the bare upsert (and every team write) fails.
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();
    team.status = "waiting".into();
    team.objective = "saved after the tracker table vanished".into();
    save(&store, &mut team).expect("the save heals the dangling triggers and persists the snapshot");

    let saved = load(&store, &sid).unwrap().unwrap();
    assert_eq!(saved.status, "waiting");
    assert_eq!(saved.objective, "saved after the tracker table vanished");
    assert!(team_meta_triggers(&store.db).is_empty(), "the three dangling triggers are dropped");
    assert!(!store.team_meta_usable(), "tracker reads fall back to the snapshots");
    assert!(is_active(&store, &sid), "a tracker read degrades to parsing the snapshot");
    // A later plain write no longer trips over a trigger naming the missing table.
    let other = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![other, r#"{"status":"ready"}"#]).unwrap();
}

#[test]
fn an_unrelated_save_failure_still_rolls_back() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    let before: String = store.db.query_row("SELECT content FROM architect_teams WHERE session_id=?1", [&sid], |row| row.get(0)).unwrap();
    store.db.execute_batch("CREATE TRIGGER reject_save BEFORE UPDATE ON architect_teams BEGIN SELECT RAISE(ABORT,'injected storage failure'); END;").unwrap();
    team.status = "completed".into();
    team.objective = "must not persist".into();
    let error = save(&store, &mut team).unwrap_err();
    assert!(error.contains("injected storage failure"), "{error}");
    let after: String = store.db.query_row("SELECT content FROM architect_teams WHERE session_id=?1", [&sid], |row| row.get(0)).unwrap();
    assert_eq!(before, after, "an unrelated failure still rolls the snapshot back");
    assert!(store.team_meta_usable(), "an unrelated failure leaves the tracker usable");
}

/// A drop that itself fails must leave the process able to heal on a later save, not
/// disabled with the dangling triggers still attached. A read-only connection makes the
/// `DROP TRIGGER` genuinely fail (SQLite rejects a trigger on `sqlite_master`, so that
/// cannot be the injector).
#[test]
fn a_failed_trigger_drop_keeps_the_process_healable() {
    let directory = std::env::temp_dir().join(format!("pandacode-team-heal-dropfail-{}", crate::storage::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("store.sqlite");
    let store = Store::open(&path).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();
    drop(store);

    let readonly = Store::open_read_only(&path).unwrap();
    let triggers: i64 = readonly.db.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN ('architect_team_meta_insert','architect_team_meta_update_clear','architect_team_meta_update_sync')",
        [], |row| row.get(0)).unwrap();
    assert_eq!(triggers, 3, "the dangling triggers are still attached");
    let blocked = readonly.db.execute_batch("DROP TRIGGER IF EXISTS architect_team_meta_insert");
    assert!(blocked.is_err(), "a read-only connection cannot drop the trigger");
    drop(readonly);

    // A writable open afterwards heals normally, so a failed drop never strands the process.
    let store = Store::open(&path).unwrap();
    let mut team = load(&store, &sid).unwrap().unwrap();
    team.status = "completed".into();
    save(&store, &mut team).expect("a later writable save heals");
    assert_eq!(load(&store, &sid).unwrap().unwrap().status, "completed");
    let _ = std::fs::remove_dir_all(&directory);
}

/// The heal is per process. A reopen must rebuild the tracker from the snapshots, so the
/// status written while trackers were off is visible again.
#[test]
fn reopening_rebuilds_the_tracker_after_a_heal() {
    let directory = std::env::temp_dir().join(format!("pandacode-team-heal-reopen-{}", crate::storage::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("store.sqlite");
    let sid;
    {
        let store = Store::open(&path).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
        let mut team = new_team(sid.clone(), config());
        team.status = "running".into();
        save(&store, &mut team).unwrap();
        store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();
        team.status = "completed".into();
        save(&store, &mut team).expect("the heal persists the snapshot without the tracker");
        assert!(!store.team_meta_usable());
    }
    let store = Store::open(&path).unwrap();
    assert!(store.team_meta_usable(), "a reopen rebuilds the trackers");
    let status: Option<String> = store.db
        .query_row("SELECT status FROM architect_team_meta WHERE session_id=?1", [&sid], |row| row.get(0))
        .ok();
    assert_eq!(status.as_deref(), Some("completed"), "the tracker is resynced from the snapshot");
    let _ = std::fs::remove_dir_all(&directory);
}

/// `save` is called inside a caller's transaction on the warm-up paths, so the heal has to
/// work there too: dropping the triggers and retrying must not need a fresh connection.
#[test]
fn a_team_save_heals_inside_a_caller_transaction() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();

    let transaction = store.db.unchecked_transaction().unwrap();
    team.status = "waiting".into();
    team.objective = "saved inside a caller transaction".into();
    save(&store, &mut team).expect("the heal works inside a caller transaction");
    transaction.commit().unwrap();

    let saved = load(&store, &sid).unwrap().unwrap();
    assert_eq!(saved.objective, "saved inside a caller transaction");
    assert!(!store.team_meta_usable());
}

/// A read can be the first thing to notice a missing tracker, before any save heals it.
/// It must degrade to the snapshots instead of reporting the team idle, which would stall a
/// running team until some later save happened to fix the tracker.
#[test]
fn a_read_notices_the_missing_tracker_and_degrades() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();

    // The status is still reachable through the snapshot, and the read heals the process.
    assert!(is_active(&store, &sid), "a running team must not read as idle");
    assert!(!store.team_meta_usable(), "the read disables the broken tracker");
    assert!(active_team_session_ids(&store).unwrap().contains(&sid));
    assert_eq!(runnable_team_rows_in(&store).unwrap().len(), 1);
}

/// Only the tracker-loss error heals: a failure that is not about `architect_team_meta`
/// must surface as an error rather than be answered with a snapshot read.
#[test]
fn a_read_error_that_is_not_the_missing_tracker_surfaces() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    // The tracker table is present but its query fails for a reason that is NOT the missing
    // table: a view of the same name whose body errors. The heal must not swallow that.
    store.db.execute_batch(
        "ALTER TABLE architect_team_meta RENAME TO architect_team_meta_moved;
         CREATE VIEW architect_team_meta AS SELECT * FROM no_such_source;",
    ).unwrap();
    assert!(store.team_meta_usable(), "the tracker itself is still there");
    let error = active_team_session_ids(&store).unwrap_err();
    assert!(error.contains("no_such_source"), "a real failure is still an error: {error}");
    assert!(store.team_meta_usable(), "a non-tracker error does not disable the tracker");
}

/// The matcher must not treat an unrelated missing table as the tracker loss.
#[test]
fn the_matcher_is_narrow() {
    assert!(team_meta_table_missing("no such table: main.architect_team_meta"));
    for other in [
        "no such table: main.architect_teams",
        "no such column: architect_team_meta.status",
        "no such table: main.architect_team_status",
        "database is locked",
    ] {
        assert!(!team_meta_table_missing(other), "{other} must not heal");
    }
}

/// A caller's transaction can roll the trigger drops back after the heal decided they were
/// gone. The snapshot-only path must re-drop them rather than fail every later save.
#[test]
fn a_rolled_back_heal_is_repaired_by_the_next_save() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();

    // Heal inside a transaction the caller then abandons: the DDL goes back with it.
    let transaction = store.db.unchecked_transaction().unwrap();
    save(&store, &mut team).expect("the heal works inside a caller transaction");
    transaction.rollback().unwrap();
    assert!(!store.team_meta_usable(), "the process stays healed after the rollback");
    let triggers: i64 = store.db.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN ('architect_team_meta_insert','architect_team_meta_update_clear','architect_team_meta_update_sync')",
        [], |row| row.get(0)).unwrap();
    assert_eq!(triggers, 3, "the rollback put the dangling triggers back");

    team.status = "completed".into();
    save(&store, &mut team).expect("the next save re-drops them instead of failing");
    assert_eq!(load(&store, &sid).unwrap().unwrap().status, "completed");
}

/// Once healed, every later save takes the snapshot-only branch. That must keep working and
/// must not try the tracker again.
#[test]
fn a_second_save_after_the_heal_still_persists() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let sid = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(sid.clone(), config());
    team.status = "running".into();
    save(&store, &mut team).unwrap();
    store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();
    save(&store, &mut team).expect("first save heals");
    team.status = "completed".into();
    save(&store, &mut team).expect("later saves use the snapshot-only path");
    assert_eq!(load(&store, &sid).unwrap().unwrap().status, "completed");
    assert!(!store.team_meta_usable(), "the heal is sticky for this process");
}
