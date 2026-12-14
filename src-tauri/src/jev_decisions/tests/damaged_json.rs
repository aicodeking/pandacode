//! Damaged saved JSON (change summaries, file details, team snapshots) never fails an assessment.
use super::*;

#[test]
fn a_non_array_file_list_reads_as_an_unreadable_diff() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let change = save_diff(&store, &task.id, 0);
    assert!(!saved_diff(&store, &task.id, None, &mut dropped).unwrap().2, "a real empty file list is complete");
    store.db.execute("UPDATE turn_changes SET summary='{\"files\":{}}' WHERE id=?1", [&change]).unwrap();
    for selected in [Some(change.as_str()), None] {
        let (items, id, incomplete) = saved_diff(&store, &task.id, selected, &mut dropped).unwrap();
        assert_eq!(id.as_deref(), Some(change.as_str()));
        assert!(incomplete && items.len() == 1 && items[0].truncated);
        assert!(items[0].text.contains("unreadable"));
    }
}

#[test]
fn an_unknown_summary_flag_keeps_healthy_file_evidence_in_an_incomplete_diff() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let change = save_diff(&store, &task.id, 1);
    for flag in [json!("false"), json!(0), json!(null)] {
        store.db.execute("UPDATE turn_changes SET summary=json_set(summary,'$.truncated',json(?2)) WHERE id=?1", params![change, flag.to_string()]).unwrap();
        for selected in [Some(change.as_str()), None] {
            let (items, _, incomplete) = saved_diff(&store, &task.id, selected, &mut dropped).unwrap();
            assert!(incomplete, "unknown truncation flag {flag}");
            assert_eq!(items[1].path.as_deref(), Some("src/file0.ts"));
            assert!(items[1].text.contains("+const keyboard = true;"));
        }
    }
}

#[test]
fn malformed_file_entries_leave_valid_saved_diff_evidence() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let change = save_diff(&store, &task.id, 2);
    // The second real file falls beyond eight raw entries. The limit applies to files we can read.
    let mixed = r#"{"files":[{"path":"src/file0.ts"},"broken",null,7,[],{},{"path":{}},{"path":false},{"path":"bad-flags","binary":"no"},{"path":"bad-flag-value","truncated":2},{"path":"\ud800"},{"path":"src/file1.ts"}]}"#;
    store.db.execute("UPDATE turn_changes SET summary=?2 WHERE id=?1", params![change, mixed]).unwrap();
    for selected in [Some(change.as_str()), None] {
        let (items, id, incomplete) = saved_diff(&store, &task.id, selected, &mut dropped).unwrap();
        assert!(incomplete);
        assert_eq!(id.as_deref(), Some(change.as_str()));
        let paths: Vec<_> = items.iter().filter_map(|item| item.path.as_deref()).collect();
        assert_eq!(paths, ["src/file0.ts", "src/file1.ts"]);
        assert!(items[1..].iter().all(|item| item.text.contains("+const keyboard = true;")));
    }
}

#[test]
fn damaged_saved_file_detail_reads_as_unavailable() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let change = save_diff(&store, &task.id, 2);
    // `CHECK(json_valid(detail))` rejects this write, so damage on disk is simulated with it off.
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    store.db.execute("UPDATE turn_change_files SET detail=?2 WHERE change_id=?1 AND path='src/file0.ts'", params![change, r#"{"patch":"diff"#]).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
    let malformed = store.db.query_row("SELECT json_extract(detail,'$.patch') FROM turn_change_files WHERE path='src/file0.ts'", [], |r| r.get::<_, Option<String>>(0));
    assert!(malformed.is_err(), "the detail really is malformed");
    let mut assert_partial = || {
        let (items, id, incomplete) = saved_diff(&store, &task.id, Some(&change), &mut dropped).expect("one damaged detail never fails the assessment");
        assert!(incomplete);
        assert_eq!(id.as_deref(), Some(change.as_str()));
        let file = |path: &str| items.iter().find(|item| item.label == path).unwrap_or_else(|| panic!("{path} listed"));
        assert_eq!(file("src/file0.ts").text, "Saved diff content is unavailable; no file contents were read.");
        assert!(file("src/file0.ts").truncated);
        assert!(file("src/file1.ts").text.contains("const keyboard = true;"), "the intact detail still reads");
    };
    assert_partial();
    store.db.execute("UPDATE turn_change_files SET detail=CAST('{\"patch\":\"' || x'ff' || '\"}' AS BLOB) WHERE change_id=?1 AND path='src/file0.ts'", [&change]).unwrap();
    assert_partial();
}

#[test]
fn damaged_saved_change_summary_reads_as_unlisted() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let change = save_diff(&store, &task.id, 2);
    // `CHECK(json_valid(summary))` rejects this write, so damage on disk is simulated with it off.
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    for damaged in [
        rusqlite::types::Value::Text(r#"{"files":[{"path":"src/file0.ts"}"#.into()),
        rusqlite::types::Value::Blob(vec![0xde, 0xad, 0xbe, 0xef, 0x00]),
    ] {
        store.db.execute("UPDATE turn_changes SET summary=?2 WHERE id=?1", params![change, damaged]).unwrap();
        let malformed = store.db.query_row("SELECT json_array_length(summary,'$.files') FROM turn_changes WHERE id=?1", [&change], |r| r.get::<_, Option<i64>>(0));
        assert!(malformed.is_err(), "the summary really is malformed");
        for selected in [Some(change.as_str()), None] {
            let (items, id, incomplete) = saved_diff(&store, &task.id, selected, &mut dropped).expect("a damaged summary never fails the assessment");
            assert_eq!(id.as_deref(), Some(change.as_str()));
            assert_eq!(items.len(), 1, "no files are listed from a damaged summary");
            assert!(items[0].text.contains("unreadable") && items[0].truncated && incomplete);
        }
    }
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
}

#[test]
fn damaged_team_provenance_omits_matching_envelopes_from_context() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let legacy = "A teammate sent a message or reported a blocker for this objective: Ship it\nWorker note: internal";
    let id = store.insert_message(&task.id, "user", legacy).unwrap();
    store.message(&task.id, "user", "Genuine request").unwrap();
    assert_eq!(transcript(&store, &task.id, 16, &mut dropped).unwrap().len(), 2, "no team");
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![task.id, format!("{{\"legacyPromptThroughId\":{id}}}")]).unwrap();
    for damaged in [
        rusqlite::types::Value::Text(format!("{{\"legacyPromptThroughId\":{id}}}")),
        rusqlite::types::Value::Text(format!("{{\"legacyPromptThroughId\":{id},")),
        rusqlite::types::Value::Text("{}".into()),
        rusqlite::types::Value::Text(r#"{"legacyPromptThroughId":null}"#.into()),
        rusqlite::types::Value::Blob(vec![0xde, 0xad, 0xbe, 0xef, 0x00]),
    ] {
        store.db.execute("UPDATE architect_teams SET content=?2 WHERE session_id=?1", params![task.id, damaged]).unwrap();
        let preview = prepared(&store, &task, "context").preview;
        assert!(preview.truncated);
        assert_eq!(preview.evidence.len(), 1);
        assert_eq!(preview.evidence[0].text, "Genuine request");
        let review = prepared(&store, &task, "review");
        assert!(review.preview.truncated);
        assert!(!review.state.contains("Worker note: internal"));
    }
    store.db.execute("UPDATE architect_teams SET content='{\"legacyPromptThroughId\":0}'", []).unwrap();
    assert_eq!(transcript(&store, &task.id, 16, &mut dropped).unwrap().len(), 2, "known cutoff precedes the lookalike");
}

#[test]
fn only_explicit_false_marks_a_saved_detail_complete() {
    let (store, task) = fixture();
    let mut dropped = Vec::new();
    let change = save_diff(&store, &task.id, 1);
    for flag in [None, Some(json!(null)), Some(json!(0)), Some(json!("false")), Some(json!(true)), Some(json!(false))] {
        let mut detail = json!({"patch":"+kept"});
        if let Some(value) = &flag { detail["truncated"] = value.clone(); }
        store.db.execute("UPDATE turn_change_files SET detail=?2 WHERE change_id=?1", params![change, detail.to_string()]).unwrap();
        let (items, _, incomplete) = saved_diff(&store, &task.id, Some(&change), &mut dropped).unwrap();
        assert_eq!(items[1].text, "+kept");
        assert_eq!(incomplete, flag != Some(json!(false)), "{flag:?}");
        assert_eq!(items[1].truncated, incomplete);
    }
}

#[test]
fn unreadable_latest_change_id_keeps_transcript_evidence() {
    let (store, task) = fixture();
    store.message(&task.id, "user", "Check keyboard controls").unwrap();
    let id = save_diff(&store, &task.id, 0);
    store.db.execute("UPDATE turn_changes SET id=CAST(X'FF' AS TEXT) WHERE id=?1", [id]).unwrap();
    let review = prepared(&store, &task, "review").preview;
    assert!(review.truncated);
    assert!(review.evidence.iter().any(|e| e.text == "Check keyboard controls"));
    assert!(review.evidence.iter().any(|e| e.id == "saved_changes" && e.truncated && e.change_id.is_none()));
}

#[test]
fn damaged_tool_evidence_preserves_other_outputs_and_marks_review_incomplete() {
    let (store, task) = fixture();
    for output in ["oldest", "middle", "newest"] {
        store.message(&task.id, "tool", output).unwrap();
    }
    let bad = store.insert_message(&task.id, "tool", "").unwrap();
    store.db.execute("UPDATE messages SET content=X'7C6F7574707574FF' WHERE id=?1", [bad]).unwrap();
    let preview = prepared(&store, &task, "review").preview;
    assert!(preview.truncated);
    let tools: Vec<_> = preview.evidence.iter().filter(|e| e.id.starts_with("tool_")).collect();
    assert_eq!(tools.len(), 3);
    for (item, expected) in tools.iter().zip(["newest", "middle", "oldest"]) {
        assert!(item.text.ends_with(expected));
    }
    assert_eq!(store.db.query_row("SELECT hex(content) FROM messages WHERE id=?1", [bad], |r| r.get::<_, String>(0)).unwrap(), "7C6F7574707574FF");
}

#[test]
fn unreadable_first_user_message_leaves_healthy_review_evidence() {
    let (store, task) = fixture();
    let bad = store.insert_message(&task.id, "user", "").unwrap();
    store.db.execute("UPDATE messages SET content=X'FF' WHERE id=?1", [bad]).unwrap();
    store.message(&task.id, "assistant", "Healthy reply").unwrap();
    let preview = prepared(&store, &task, "review").preview;
    assert!(preview.truncated);
    assert!(preview.evidence.iter().any(|e| e.text == "Healthy reply"));
    assert!(!preview.evidence.iter().any(|e| e.id == "objective"));
}

#[test]
fn unreadable_and_foreign_assessments_leave_owned_reports_in_history() {
    let (store, task) = fixture();
    store.message(&task.id, "user", "Find the keyboard fix").unwrap();
    let prepared = prepared(&store, &task, "context");
    let scored = evaluation(&prepared, 0.9);
    let report = build_report(&task.id, prepared, scored);
    persist(&store, &report).unwrap();
    let mut foreign = report.clone();
    foreign.session_id = "other".into();
    store.db.execute("INSERT INTO jev_assessments VALUES('foreign',?1,0,?2)", params![task.id, serde_json::to_string(&foreign).unwrap()]).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=ON").unwrap();
    store.db.execute("INSERT INTO jev_assessments VALUES('broken',?1,1,X'FF')", [&task.id]).unwrap();
    store.db.execute_batch("PRAGMA ignore_check_constraints=OFF").unwrap();
    let reports = list(&store, &task.id).unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].id, report.id);
}
