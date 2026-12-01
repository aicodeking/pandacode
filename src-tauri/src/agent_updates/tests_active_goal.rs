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
