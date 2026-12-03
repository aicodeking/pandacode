//! The install admission's active-goal check (`ACTIVE_GOAL_SQL`).
use super::*;

#[test]
fn active_goal_check_reads_the_goal_index_and_skips_damaged_goals() {
    let (state, project_id) = crate::concurrent_task_tests::test_state();
    {
        let store = state.store.lock().unwrap();
        let mut plan = store.db.prepare(&format!("EXPLAIN QUERY PLAN {ACTIVE_GOAL_SQL}")).unwrap();
        let plan: Vec<String> = plan.query_map([], |row| row.get::<_, String>(3)).unwrap().map(|line| line.unwrap()).collect();
        // The partial index holds only active goals, so walking it reads no other task row.
        assert!(plan.iter().any(|line| line == "SCAN sessions USING INDEX sessions_active_goal"), "{plan:#?}");
        assert!(!plan.iter().any(|line| line.starts_with("SCAN sessions") && !line.contains(" USING ")), "{plan:#?}");
        let task = store.create_session(&project_id, "codex", "default", "ask").unwrap();
        let active = |goal: &str| {
            store.db.execute("UPDATE sessions SET goal_state=?2 WHERE id=?1", [task.id.as_str(), goal]).unwrap();
            store.db.query_row(ACTIVE_GOAL_SQL, [], |row| row.get::<_, bool>(0))
        };
        assert_eq!(active(r#"{"status":"active""#), Ok(false), "a damaged goal reads as inactive");
        assert_eq!(active(r#"{"status":"paused"}"#), Ok(false));
        assert_eq!(active(r#"{"status":"active"}"#), Ok(true));
    }
    assert_eq!(reserve_install(&state).err().as_deref(), Some("Pause active goals before updating an agent."));
}

#[test]
fn an_unreadable_goal_blocks_the_install_and_names_its_task() {
    let (state, project_id) = crate::concurrent_task_tests::test_state();
    let task = {
        let store = state.store.lock().unwrap();
        let task = store.create_session(&project_id, "codex", "default", "ask").unwrap();
        // "paused" + NUL + 0xFF: json_valid alone reads a paused goal and would admit the install.
        store
            .db
            .execute(
                "UPDATE sessions SET title='Nightly audit',goal_state=CAST(X'7b22737461747573223a22706175736564227d00ff' AS TEXT) WHERE id=?1",
                [task.id.as_str()],
            )
            .unwrap();
        task
    };
    assert_eq!(
        reserve_install(&state).err().as_deref(),
        Some(format!("Cannot update an agent while a saved goal is unreadable in task \"Nightly audit\" ({}).", task.id).as_str())
    );
    // A title that does not read itself still names the task by its ID.
    state.store.lock().unwrap().db.execute("UPDATE sessions SET title=X'FF' WHERE id=?1", [&task.id]).unwrap();
    assert_eq!(
        reserve_install(&state).err().as_deref(),
        Some(format!("Cannot update an agent while a saved goal is unreadable in task {}.", task.id).as_str())
    );
}

#[test]
fn a_team_snapshot_with_a_damaged_suffix_blocks_the_install() {
    let (state, project_id) = crate::concurrent_task_tests::test_state();
    {
        let store = state.store.lock().unwrap();
        let lead = store.create_session(&project_id, "codex", "default", "ask").unwrap();
        // '{"status":"completed"}' + NUL + 0xFF: reads as completed to json_valid alone.
        store
            .db
            .execute(
                "INSERT INTO architect_teams(session_id,content)
                 VALUES(?1,CAST(X'7b22737461747573223a22636f6d706c65746564227d00ff' AS TEXT))",
                [lead.id.as_str()],
            )
            .unwrap();
    }
    assert_eq!(
        reserve_install(&state).err().as_deref(),
        Some("Cannot update an agent while a saved team snapshot is malformed JSON.")
    );
}
