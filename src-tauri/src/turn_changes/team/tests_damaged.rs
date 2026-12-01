//! Damaged rows on disk never fail a team rollup: an unreadable team snapshot (logged), worker
//! summary or parent summary is skipped. `CHECK(json_valid(summary))` rejects damaged summaries,
//! so the damage is written with it off.
use super::tests::{capture, empty, unmerged_sources, TeamFixture};
use super::*;

#[test]
fn rejected_summaries_do_not_exhaust_the_rollup_source_limit() {
    let f = TeamFixture::new();
    persist_as(&f.store, &f.worker, "healthy");
    for i in 0..=SOURCES {
        let message = f.store.insert_message(&f.worker, "changes", "").unwrap();
        f.store.db.execute("INSERT INTO turn_changes(id,session_id,message_id,summary,created_at,diff_bytes)
            VALUES(?1,?2,?3,'{\"attributed\":true}',0,0)", params![format!("broken-{i}"), f.worker, message]).unwrap();
    }
    let mut parent = empty();
    assert_eq!(merge(&f.store, &f.parent, &mut parent).unwrap(), ["healthy"]);
    assert!(parent.summary.truncated);
    assert_eq!(parent.details[0].patch, "+line");
    persist(&f.store, &f.parent, empty()).unwrap();
    assert!(merge(&f.store, &f.parent, &mut empty()).unwrap().is_empty());
}

#[test]
fn unreadable_capture_ids_and_byte_counts_leave_healthy_previews_available() {
    let f = TeamFixture::new();
    for (id, bytes) in [
        (rusqlite::types::Value::Blob(vec![0xff]), rusqlite::types::Value::Integer(i64::MAX)),
        ("odd-count".to_owned().into(), rusqlite::types::Value::Text("unknown".into())),
    ] {
        let message = f.store.insert_message(&f.worker, "changes", "").unwrap();
        f.store.db.execute("INSERT INTO turn_changes VALUES(?1,?2,?3,'{\"attributed\":true}',0,?4)",
            params![id, f.worker, message, bytes]).unwrap();
    }
    persist_as(&f.store, &f.worker, "healthy");
    let mut parent = empty();
    assert_eq!(merge(&f.store, &f.parent, &mut parent).unwrap(), ["healthy"]);
    assert!(parent.summary.truncated);
    assert_eq!(parent.details[0].patch, "+line");
    assert_eq!(f.store.db.query_row("SELECT diff_bytes FROM turn_changes WHERE id=X'FF'", [], |r| r.get::<_, i64>(0)).unwrap(), i64::MAX);
}

/// Overwrites capture `id`'s summary with text that is not JSON.
fn damage(store: &Store, id: &str) {
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    let changed = store.db.execute("UPDATE turn_changes SET summary='{\"attributed\":true' WHERE id=?1", [id]).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
    assert_eq!(changed, 1);
}

/// Persists an attributed capture with summary ID `id` for task `sid`.
fn persist_as(store: &Store, sid: &str, id: &str) {
    let mut change = capture(&format!("{id}.txt"), "+line");
    change.summary.id = id.into();
    persist(store, sid, change).unwrap();
}

#[test]
fn damaged_team_snapshots_read_as_no_workers_without_failing() {
    let f = TeamFixture::new();
    let mut valid = empty();
    valid.summary.id = "valid".into();
    persist(&f.store, &f.worker, valid).unwrap();
    let project = f.store.session(&f.parent).unwrap().project_id;
    for (idx, content) in [
        rusqlite::types::Value::Text("{\"workers\":[".into()),
        rusqlite::types::Value::Blob(vec![0xde, 0xad, 0xbe, 0xef, 0x00]),
        rusqlite::types::Value::Text(r#"{"workers":["not an object",7,null]}"#.into()),
    ]
    .into_iter()
    .enumerate()
    {
        let session = || f.store.create_session(&project, "codex", "default", "ask").unwrap().id;
        let (lead, member) = (session(), session());
        f.store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![lead, content]).unwrap();
        f.store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker',?2)", params![lead, member]).unwrap();
        let mut capture = empty();
        capture.summary.id = format!("damaged-{idx}");
        persist(&f.store, &member, capture).unwrap();
        assert_eq!(unmerged_sources(&f.store, &lead), Ok(vec![]), "damaged team {idx}");
        // The first two cannot be read at all, so their skipped rollup is logged.
        assert_eq!(team_snapshot_unreadable(&f.store, &lead), idx < 2, "damaged team {idx}");
    }
    assert_eq!(
        unmerged_sources(&f.store, &f.parent).unwrap(),
        [("valid".into(), f.worker.clone())],
        "a valid team beside damaged ones is unchanged"
    );
    assert!(!team_snapshot_unreadable(&f.store, &f.parent));
}

#[test]
fn a_damaged_worker_summary_on_the_first_page_is_skipped() {
    let f = TeamFixture::new();
    let (older, newer) = (storage::id(), storage::id());
    persist_as(&f.store, &f.worker, &older);
    persist_as(&f.store, &f.worker, &newer);
    damage(&f.store, &newer);
    assert_eq!(unmerged_sources(&f.store, &f.parent), Ok(vec![(older.clone(), f.worker.clone())]));
    let mut parent = empty();
    assert_eq!(merge(&f.store, &f.parent, &mut parent), Ok(vec![older.clone()]));
    assert_eq!(parent.summary.files.len(), 1, "the readable capture's file is rolled up");
}

#[test]
fn large_undecodable_summaries_leave_room_for_readable_sources() {
    let f = TeamFixture::new();
    persist_as(&f.store, &f.worker, "healthy");
    for (id, len) in [("within-limit", TURN_BYTES - 1), ("over-limit", TURN_BYTES + 1)] {
        persist_as(&f.store, &f.worker, id);
        let prefix = r#"{"attributed":true,"files":""#;
        let summary = format!("{prefix}{}\"}}", "x".repeat(len - prefix.len() - 2));
        f.store.db.execute("UPDATE turn_changes SET summary=?2 WHERE id=?1", params![id, summary]).unwrap();
    }
    let parent = empty();
    let id = parent.summary.id.clone();
    persist(&f.store, &f.parent, parent).unwrap();
    let summary = summary(&f.store, &f.parent, &id).unwrap();
    assert!(summary.truncated && summary.error.is_some());
    assert_eq!(summary.files.len(), 1);
    assert_eq!(detail(&f.store, &f.parent, &id, "healthy.txt").unwrap().patch, "+line");
    assert!(!unmerged_sources(&f.store, &f.parent).unwrap().iter().any(|(id, _)| id == "healthy"));
}

#[test]
fn a_damaged_worker_summary_on_a_later_page_is_skipped() {
    let f = TeamFixture::new();
    let count = INITIAL_WORKER_PAGE as usize + 8;
    for n in 0..count {
        persist_as(&f.store, &f.worker, &format!("source-{n:03}"));
    }
    // The oldest capture is read only by the second page.
    damage(&f.store, "source-000");
    let expected: Vec<(String, String)> = (1..count).rev().map(|n| (format!("source-{n:03}"), f.worker.clone())).collect();
    assert_eq!(unmerged_sources(&f.store, &f.parent), Ok(expected));
}

#[test]
fn parent_capture_decodes_blob_json_and_skips_unreadable_worker_summaries() {
    let f = TeamFixture::new();
    let (text, blob, invalid_utf8, wrong_shape) = (storage::id(), storage::id(), storage::id(), storage::id());
    for id in [&text, &blob, &invalid_utf8, &wrong_shape] {
        persist_as(&f.store, &f.worker, id);
    }
    let db = &f.store.db;
    db.execute("UPDATE turn_changes SET summary=CAST(summary AS BLOB) WHERE id=?1", [&blob]).unwrap();
    db.execute("UPDATE turn_change_files SET detail=CAST(detail AS BLOB) WHERE change_id=?1", [&blob]).unwrap();
    db.execute("UPDATE turn_changes SET summary=CAST(substr(summary,1,length(summary)-1) || ',\"extra\":\"' || x'ff' || '\"}' AS BLOB) WHERE id=?1", [&invalid_utf8]).unwrap();
    db.execute("UPDATE turn_changes SET summary=json_set(summary,'$.files',42) WHERE id=?1", [&wrong_shape]).unwrap();
    assert_eq!(unmerged_sources(&f.store, &f.parent).unwrap().len(), 4, "all four pass the SQL guard");

    let own = capture("own.txt", "+own");
    let parent_id = own.summary.id.clone();
    persist(&f.store, &f.parent, own).unwrap();
    let parent = summary(&f.store, &f.parent, &parent_id).unwrap();
    assert!(parent.truncated);
    assert!(parent.error.is_some());
    assert_eq!(parent.files.len(), 3);
    for (path, patch) in [(format!("{text}.txt"), "+line"), (format!("{blob}.txt"), "+line"), ("own.txt".into(), "+own")] {
        assert_eq!(detail(&f.store, &f.parent, &parent_id, &path).unwrap().patch, patch);
    }
    assert_eq!(unmerged_sources(&f.store, &f.parent).unwrap(), [(wrong_shape, f.worker.clone()), (invalid_utf8, f.worker.clone())]);
    assert_eq!(detail(&f.store, &f.worker, &blob, &format!("{blob}.txt")).unwrap().patch, "+line");
}

#[test]
fn unreadable_worker_detail_keeps_other_file_patches() {
    let f = TeamFixture::new();
    let mut worker = capture("broken.txt", "+broken");
    let id = worker.summary.id.clone();
    let healthy = capture("healthy.txt", "+healthy");
    worker.summary.files.extend(healthy.summary.files);
    worker.details.extend(healthy.details);
    persist(&f.store, &f.worker, worker).unwrap();
    f.store.db.execute("UPDATE turn_change_files SET detail=CAST('{\"patch\":\"' || x'ff' || '\"}' AS BLOB) WHERE change_id=?1 AND path='broken.txt'", [&id]).unwrap();
    let mut parent = empty();
    assert_eq!(merge(&f.store, &f.parent, &mut parent).unwrap(), [id]);
    assert!(parent.summary.truncated);
    let broken = parent.details.iter().find(|d| d.path == "broken.txt").unwrap();
    assert!(broken.truncated && broken.patch.is_empty() && broken.error.is_some());
    assert_eq!(parent.details.iter().find(|d| d.path == "healthy.txt").unwrap().patch, "+healthy");
}

#[test]
fn a_damaged_parent_summary_lists_no_merged_sources() {
    let f = TeamFixture::new();
    persist_as(&f.store, &f.parent, "parent");
    damage(&f.store, "parent");
    persist_as(&f.store, &f.worker, "worker");
    assert_eq!(unmerged_sources(&f.store, &f.parent), Ok(vec![("worker".into(), f.worker.clone())]));
}

/// A lead (with one member) whose team snapshot is `content`, by session ID.
fn lead_with_team(f: &TeamFixture, content: &str) -> String {
    let project = f.store.session(&f.parent).unwrap().project_id;
    let lead = f.store.create_session(&project, "codex", "default", "ask").unwrap().id;
    f.store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![lead, content]).unwrap();
    lead
}

#[test]
fn the_unreadable_check_reads_the_tracker_not_the_snapshot() {
    let f = TeamFixture::new();
    let damaged = lead_with_team(&f, "{\"workers\":[");
    assert!(team_snapshot_unreadable(&f.store, &damaged));
    // The tracker answers: flip its flags against the snapshots and the answer follows them.
    f.store.db.execute("UPDATE architect_team_meta SET valid_json=1 WHERE session_id=?1", [&damaged]).unwrap();
    f.store.db.execute("UPDATE architect_team_meta SET valid_json=0 WHERE session_id=?1", [&f.parent]).unwrap();
    assert!(!team_snapshot_unreadable(&f.store, &damaged), "the tracker, not the snapshot, was read");
    assert!(team_snapshot_unreadable(&f.store, &f.parent), "the tracker, not the snapshot, was read");
}

#[test]
fn the_unreadable_check_falls_back_to_the_snapshot_without_a_tracker_row() {
    let f = TeamFixture::new();
    let damaged = lead_with_team(&f, "{\"workers\":[");
    f.store.db.execute("DELETE FROM architect_team_meta", []).unwrap();
    assert!(team_snapshot_unreadable(&f.store, &damaged));
    assert!(!team_snapshot_unreadable(&f.store, &f.parent));
    assert!(!team_snapshot_unreadable(&f.store, &f.worker), "no team at all reads as readable");
}

#[test]
fn the_unreadable_check_falls_back_to_the_snapshot_without_usable_trackers() {
    // A newer schema: the trackers may be stale, so the snapshot is parsed.
    let f = TeamFixture::new();
    let damaged = lead_with_team(&f, "{\"workers\":[");
    f.store.db.execute("UPDATE architect_team_meta SET valid_json=1-valid_json", []).unwrap();
    f.store.disable_team_trackers();
    assert!(team_snapshot_unreadable(&f.store, &damaged));
    assert!(!team_snapshot_unreadable(&f.store, &f.parent));
}

#[test]
fn the_unreadable_check_falls_back_when_the_tracker_table_is_gone() {
    // Another build's repair dropped the tracker: the check disables trackers and reads snapshots.
    let f = TeamFixture::new();
    let damaged = lead_with_team(&f, "{\"workers\":[");
    f.store.db.execute_batch("DROP TABLE architect_team_meta").unwrap();
    assert!(f.store.team_meta_usable());
    assert!(team_snapshot_unreadable(&f.store, &damaged));
    assert!(!f.store.team_meta_usable(), "the missing table disabled the trackers");
    assert!(!team_snapshot_unreadable(&f.store, &f.parent));
}
