use super::*;

#[test]
fn export_separates_requested_and_reported_models_for_this_task_and_its_workers() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let lead = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
    let worker = store.create_session(&project.id, "codex", "default", "auto").unwrap();
    let unrelated = store.create_session(&project.id, "claude", "another-model", "auto").unwrap();
    store.db.execute(
        "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES (?1,'reviewer',?2)",
        [&lead.id, &worker.id],
    ).unwrap();
    let turn = store.insert_message(&lead.id, "user", "Lead prompt").unwrap();
    let review = store.insert_message(&worker.id, "coordination", "Review request").unwrap();
    let other = store.insert_message(&unrelated.id, "user", "Unrelated prompt").unwrap();
    store.record_requested_model(turn, "claude", "sonnet", Some("high")).unwrap();
    store.record_reported_model(turn, "claude-sonnet-5-5").unwrap();
    store.record_requested_model(review, "codex", "default", None).unwrap();
    store.record_requested_model(other, "claude", "another-model", None).unwrap();
    let export = export_task_text(&store, &lead.id).unwrap();
    assert!(export.contains("## Model selections"));
    assert!(export.contains("Lead · `claude` · requested `sonnet` · reported `claude-sonnet-5-5` · effort `high`"));
    assert!(export.contains("Worker `reviewer` · `codex` · requested `default` · model unreported"));
    assert!(!export.contains("another-model"));
    assert!(!export.contains("Review request"));
    assert!(export_task_text(&store, &worker.id).unwrap().contains("Worker `reviewer`"));
    store.db.execute("DELETE FROM messages WHERE id=?1", [review]).unwrap();
    assert!(!export_task_text(&store, &lead.id).unwrap().contains("reviewer"));
}

#[test]
fn export_unwraps_a_failed_turns_envelope_and_keeps_plain_rows() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
    let text = "API Error: 529 Overloaded";
    let envelope = serde_json::json!({
        "type": "turn_failure",
        "version": 1,
        "failure": "transient",
        "text": text,
    })
    .to_string();
    store.insert_message(&task.id, "error", &envelope).unwrap();
    store.insert_message(&task.id, "error", "prompt is too long").unwrap();
    store.insert_message(&task.id, "assistant", "Working on it").unwrap();
    let export = export_task_text(&store, &task.id).unwrap();
    assert!(export.contains(text), "a classified failure exports its raw text");
    assert!(!export.contains("turn_failure"), "the envelope JSON must not leak into the export");
    assert!(export.contains("prompt is too long"), "a plain error row exports as itself");
    assert!(export.contains("Working on it"), "other rows are unchanged");
}
