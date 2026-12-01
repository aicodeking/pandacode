//! `sessions_active_goal` and the startup goal pause: a damaged `goal_state` is skipped, and the
//! 0.3.156–0.3.170 index (whose predicate the pause no longer repeats) is rebuilt on open.

use super::super::sql::PAUSE_GOALS_SQL;
use super::super::tests_sessions::empty_session;
use super::super::*;
use super::tests::{current_database, v38_counts, HEALTHY};
use super::*;
use super::goal_index::ACTIVE_GOAL_INDEX;

/// The index as 0.3.156–0.3.170 created it.
pub(super) const RELEASED_GOAL_INDEX: &str = "CREATE INDEX sessions_active_goal ON sessions(id) WHERE json_valid(goal_state) AND json_extract(goal_state,'$.status')='active'";
const DAMAGED_GOAL: &str = r#"{"status":"active""#;

/// Adds a task `id` beside the fixture's first one, with `goal` as its `goal_state`.
fn add_goal(db: &Connection, id: &str, goal: &str) {
    db.execute(
        "INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,goal_state)
         SELECT ?1,project_id,?1,provider,model,mode,'idle',1,1,?2 FROM sessions LIMIT 1",
        params![id, goal],
    )
    .unwrap();
}

fn goal(db: &Connection, id: &str) -> String {
    db.query_row("SELECT goal_state FROM sessions WHERE id=?1", [id], |row| row.get(0)).unwrap()
}

pub(super) fn goal_index_sql(db: &Connection) -> String {
    db.query_row("SELECT sql FROM sqlite_master WHERE type='index' AND name='sessions_active_goal'", [], |row| row.get(0)).unwrap()
}

#[test]
fn pausing_goals_skips_a_damaged_goal_state() {
    let (store, _) = empty_session();
    add_goal(&store.db, "active", r#"{"status":"active","objective":"Ship"}"#);
    add_goal(&store.db, "done", r#"{"status":"complete"}"#);
    // JSON5 is not RFC 8259 text, so as before (and as the goal code reads it) it is not active.
    add_goal(&store.db, "json5", "{status:'active',}");
    add_goal(&store.db, "damaged", DAMAGED_GOAL);
    let malformed = store.db.query_row("SELECT json_extract(goal_state,'$.status') FROM sessions WHERE id='damaged'", [], |row| row.get::<_, Option<String>>(0));
    assert!(malformed.is_err(), "the goal really is malformed");

    assert_eq!(store.db.execute(PAUSE_GOALS_SQL, []).expect("a damaged goal never fails the pause"), 1);
    assert_eq!(goal(&store.db, "active"), r#"{"status":"paused","objective":"Ship"}"#);
    assert_eq!(goal(&store.db, "done"), r#"{"status":"complete"}"#);
    assert_eq!(goal(&store.db, "json5"), "{status:'active',}");
    assert_eq!(goal(&store.db, "damaged"), DAMAGED_GOAL);
}

#[test]
fn the_released_goal_index_is_rebuilt_on_open() {
    let (_directory, path) = current_database("goal-index");
    let db = Connection::open(&path).unwrap();
    assert!(!v38_objects_present(&db).unwrap().stale_goal_index, "a current database has the current index");
    db.execute_batch(&format!("DROP INDEX sessions_active_goal; {RELEASED_GOAL_INDEX};")).unwrap();
    add_goal(&db, "active", r#"{"status":"active"}"#);
    add_goal(&db, "damaged", DAMAGED_GOAL);
    let objects = v38_objects_present(&db).unwrap();
    assert!(objects.stale_goal_index);
    assert_eq!(objects.found, V38_OBJECTS - 1, "the released index does not count as healthy");
    drop(db);

    let store = Store::open(&path).unwrap();
    assert_eq!(goal_index_sql(&store.db), concat!("CREATE INDEX sessions_active_goal ON sessions(id) WHERE ", super::super::sql::active_goal_pred!()));
    assert!(!v38_objects_present(&store.db).unwrap().stale_goal_index);
    assert_eq!(v38_counts(&store.db), HEALTHY);
    // The open's recovery paused the active goal and left the damaged one alone.
    assert_eq!(goal(&store.db, "active"), r#"{"status":"paused"}"#);
    assert_eq!(goal(&store.db, "damaged"), DAMAGED_GOAL);
    drop(store);

    // A rebuilt index is healthy on the next open, so nothing is rebuilt again.
    let db = Connection::open(&path).unwrap();
    assert_eq!(v38_counts(&db), HEALTHY);
}

#[test]
fn a_failed_goal_index_rebuild_keeps_the_old_index() {
    // A stale index that covers no row, so the rebuilt one needs pages the dropped one never held.
    const STALE: &str = "CREATE INDEX sessions_active_goal ON sessions(id) WHERE 0";
    let (_directory, path) = current_database("goal-index-full");
    let mut db = Connection::open(&path).unwrap();
    db.execute_batch(&format!("DROP INDEX sessions_active_goal; {STALE};")).unwrap();
    for n in 0..2000 {
        add_goal(&db, &format!("active-goal-{n:04}-padding-padding-padding"), r#"{"status":"active"}"#);
    }
    db.execute_batch("VACUUM;").unwrap();
    let before = v38_counts(&db);
    // A real disk-full CREATE INDEX: the database may not grow by a single page.
    let pages: i64 = db.query_row("PRAGMA page_count", [], |row| row.get(0)).unwrap();
    db.pragma_update(None, "max_page_count", pages).unwrap();

    // (a) Only the goal index is stale: the failure is logged, the open is not failed, and the
    // drop is rolled back with the create.
    assert_eq!(repair_v38_objects(&mut db, SCHEMA_VERSION), Ok(()));
    assert!(db.is_autocommit());
    assert_eq!(goal_index_sql(&db), STALE, "the old index stays");
    assert!(v38_objects_present(&db).unwrap().stale_goal_index);
    assert_eq!(v38_counts(&db), before);

    // (b) A tracker trigger is missing too (fatal): the goal rebuild still fails alone, the old
    // index stays and the tracker repair commits.
    db.execute_batch("DROP TRIGGER running_tools_insert;").unwrap();
    assert_eq!(repair_v38_objects(&mut db, SCHEMA_VERSION), Ok(()));
    assert_eq!(goal_index_sql(&db), STALE, "the old index stays");
    assert_eq!(v38_counts(&db), before, "the tracker trigger was restored");
    drop(db);

    // (c) With room to grow, the next open rebuilds it.
    let store = Store::open(&path).unwrap();
    assert_eq!(goal_index_sql(&store.db), ACTIVE_GOAL_INDEX);
    assert_eq!(v38_counts(&store.db), HEALTHY);
}
