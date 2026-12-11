//! A failed turn run again: what the retry sends (resume vs resend), what its error row saves
//! (the failure envelope), and the claim that reuses the turn's prompt row.

use super::*;
use std::sync::Mutex;

fn task() -> (Store, String) {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "ask").unwrap();
    (store, task.id)
}

#[test]
fn a_retry_resumes_an_established_session_and_resends_without_one() {
    // A saved harness session continues where the turn stopped, and must not fall through to a
    // fresh session (a fresh one never saw the turn).
    let (prompt, resume) = retry_turn(Some("sess_1"), "Fix the build");
    assert_eq!(prompt, "Continue where you left off.");
    assert!(resume);
    // A blank id is no session.
    let (prompt, resume) = retry_turn(Some("  "), "Fix the build");
    assert_eq!(prompt, "Fix the build");
    assert!(!resume);
    // No session ever established: the original message goes out again.
    let (prompt, resume) = retry_turn(None, "Fix the build");
    assert_eq!(prompt, "Fix the build");
    assert!(!resume);
}

#[test]
fn a_classified_error_saves_its_envelope_and_any_other_stays_plain_text() {
    let (store, sid) = task();
    let assistant = Mutex::new(String::new());
    let mut auth = event(&sid, "error", "Muse Code is not signed in. Run `muse login` in a terminal, then send again.");
    auth.data = Some(serde_json::json!({ "failure": "auth", "loginCommand": "muse login" }));
    save_agent_activity(&store, &assistant, &mut auth, None).unwrap();
    let mut transient = event(&sid, "error", "API Error: 529 Overloaded");
    transient.data = Some(serde_json::json!({ "failure": "transient" }));
    save_agent_activity(&store, &assistant, &mut transient, None).unwrap();
    save_agent_activity(&store, &assistant, &mut event(&sid, "error", "prompt is too long"), None).unwrap();

    let rows: Vec<(String, String)> = store
        .db
        .prepare("SELECT role,content FROM messages WHERE session_id=?1 AND role='error' ORDER BY id")
        .unwrap()
        .query_map([&sid], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 3);
    let envelope: serde_json::Value = serde_json::from_str(&rows[0].1).unwrap();
    assert_eq!(envelope["type"], "turn_failure");
    assert_eq!(envelope["version"], 1);
    assert_eq!(envelope["failure"], "auth");
    assert_eq!(envelope["loginCommand"], "muse login");
    assert_eq!(envelope["text"], "Muse Code is not signed in. Run `muse login` in a terminal, then send again.");
    assert!(serde_json::from_str::<serde_json::Value>(&rows[2].1).is_err(), "an unclassified error row stays plain text");
}

#[test]
fn last_failed_turn_reads_the_classified_row_and_its_prompt() {
    let (store, sid) = task();
    assert!(store.last_failed_turn(&sid).unwrap().is_none(), "nothing saved yet");
    store.begin_task_turn(&sid, "Build a game").unwrap();
    let mut error = event(&sid, "error", "Request timed out after 60 s");
    error.data = Some(serde_json::json!({ "failure": "transient" }));
    save_agent_activity(&store, &Mutex::new(String::new()), &mut error, None).unwrap();
    let failed = store.last_failed_turn(&sid).unwrap().unwrap();
    assert_eq!(failed.text, "Build a game");
    assert_eq!(failed.failure.as_deref(), Some("transient"));
    assert_eq!(failed.login_command, None);
    assert!(store.message_page(&sid, None).unwrap().messages.iter().filter(|m| m.role == "user").count() == 1, "one prompt row");
    // A later user turn means the failed turn is no longer the last one.
    store.finish_task_turn(&sid, false, false).unwrap();
    store.begin_task_turn(&sid, "Never mind, do this instead").unwrap();
    store.finish_task_turn(&sid, true, false).unwrap();
    let failed = store.last_failed_turn(&sid).unwrap().unwrap();
    assert!(store.has_message_after(&sid, failed.error_id, "user").unwrap(), "the thread moved on");
}

#[test]
fn retrying_claims_the_task_and_reuses_its_prompt_row() {
    let (store, sid) = task();
    store.begin_task_turn(&sid, "Build a game").unwrap();
    save_agent_activity(&store, &Mutex::new(String::new()), &mut event(&sid, "error", "Request timed out after 60 s"), None).unwrap();
    store.finish_task_turn(&sid, false, false).unwrap();
    let failed = store.last_failed_turn(&sid).unwrap().unwrap();
    // While the task runs again, a retry is refused like any new turn.
    let steer = store.begin_task_turn(&sid, "Steer").unwrap();
    assert_eq!(
        store.retry_task_turn(&sid, failed.message_id).unwrap_err(),
        "Restore or reopen the task and stop its agent before starting it."
    );
    store.finish_task_turn(&sid, true, false).unwrap();
    store.retry_task_turn(&sid, failed.message_id).unwrap();
    let rows: Vec<i64> = store
        .db
        .prepare("SELECT id FROM messages WHERE session_id=?1 AND role='user' ORDER BY id")
        .unwrap()
        .query_map([&sid], |r| r.get(0))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows, vec![failed.message_id, steer], "the claim saves no new prompt row");
    // A row from another task is not a prompt of this one.
    let other = store.create_session(&store.session(&sid).unwrap().project_id, "claude", "sonnet", "ask").unwrap();
    store.begin_task_turn(&other.id, "Other task").unwrap();
    save_agent_activity(&store, &Mutex::new(String::new()), &mut event(&other.id, "error", "boom"), None).unwrap();
    store.finish_task_turn(&other.id, false, false).unwrap();
    store.finish_task_turn(&sid, true, false).unwrap();
    let other_row = store.last_failed_turn(&other.id).unwrap().unwrap();
    assert_eq!(
        store.retry_task_turn(&sid, other_row.message_id).unwrap_err(),
        "Nothing to retry."
    );
}
