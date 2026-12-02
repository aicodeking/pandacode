//! A saved harness session the CLI no longer has (Claude Code's `--resume` refusal).
//!
//! Claude Code fails at startup with `No conversation found with session ID: …` when the
//! task's saved `resume_id` names a session it has lost. Nothing else ever clears that ID, so
//! every later message would fail the same way. The run's end clears it and queues a context
//! handoff (`context_recovery`), so the next message starts a fresh session that carries the
//! conversation forward, and the user sees a clear explanation instead of the raw error.
use crate::{storage::Store, Result};
use rusqlite::params;

/// Shown in place of the harness's raw error.
pub(crate) const MESSAGE: &str = "Claude Code no longer has this task's saved session, so the next message starts a new session with this conversation's history. Send your message again.";

const REFUSAL: &str = "no conversation found with session id";

/// Whether a run's error is the harness refusing the saved session the run resumed.
pub(crate) fn refused(provider: &str, resume_id: Option<&str>, error: &str) -> bool {
    matches!(provider, "claude" | "glm" | "mimo" | "alibaba")
        && resume_id.is_some_and(|id| !id.trim().is_empty())
        && error.to_ascii_lowercase().contains(REFUSAL)
}

/// Clears the refused resume ID and queues the conversation for the next message, in one
/// transaction. `refused` holds the IDs this run started from or reported before failing; a
/// stored ID that is none of them is newer and is left alone. Returns whether it cleared.
pub(crate) fn recover(store: &Store, sid: &str, refused: &[&str]) -> Result<bool> {
    let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(stored) = store.session(sid)?.resume_id.filter(|id| !id.trim().is_empty()) else {
        return Ok(false);
    };
    if !refused.contains(&stored.as_str()) {
        return Ok(false);
    }
    crate::context_recovery::queue(store, sid)?;
    store
        .db
        .execute(
            "UPDATE sessions SET resume_id=NULL,context_used_tokens=NULL,context_window=NULL WHERE id=?1 AND resume_id=?2",
            params![sid, stored],
        )
        .map_err(|e| e.to_string())?;
    transaction.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const CLAUDE_ERROR: &str = r#"["No conversation found with session ID: 8bfa5a7e-0000-4000-8000-000000000000"]"#;

    #[test]
    fn a_claude_harness_refusing_its_saved_session_is_recognised() {
        for provider in ["claude", "glm", "mimo", "alibaba"] {
            assert!(refused(provider, Some("8bfa5a7e"), CLAUDE_ERROR), "{provider}");
        }
        assert!(refused("claude", Some("8bfa5a7e"), "no conversation found with session id: x"));
    }

    #[test]
    fn other_providers_runs_without_a_resume_id_and_unrelated_errors_are_not() {
        assert!(!refused("codex", Some("8bfa5a7e"), CLAUDE_ERROR));
        assert!(!refused("opencode", Some("8bfa5a7e"), CLAUDE_ERROR));
        assert!(!refused("claude", None, CLAUDE_ERROR));
        assert!(!refused("claude", Some("  "), CLAUDE_ERROR));
        assert!(!refused("claude", Some("8bfa5a7e"), "API Error: 529 Overloaded"));
        assert!(!refused("claude", Some("8bfa5a7e"), ""));
    }

    fn task(store: &Store) -> crate::storage::Session {
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        store.create_session(&project.id, "claude", "sonnet", "auto").unwrap()
    }

    #[test]
    fn recovery_clears_the_refused_session_and_restores_the_conversation_next_time() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let task = task(&store);
        store.message(&task.id, "user", "Earlier request").unwrap();
        store.message(&task.id, "assistant", "Earlier answer").unwrap();
        store.resume(&task.id, "lost-session").unwrap();
        store.message(&task.id, "user", "Request that failed").unwrap();
        store.message(&task.id, "error", "raw harness error").unwrap();

        assert!(recover(&store, &task.id, &["lost-session"]).unwrap());
        let task = store.session(&task.id).unwrap();
        assert_eq!(task.resume_id, None);
        let queued: bool = store
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM context_recovery WHERE session_id=?1)", [&task.id], |r| r.get(0))
            .unwrap();
        assert!(queued);
        let (prompt, through) = crate::context_recovery::prepare(&store, &task, "Send it again").unwrap();
        assert!(through.is_some());
        assert!(prompt.contains("Earlier request") && prompt.contains("Earlier answer"));
        // `prepare` carries the request that failed too, so “try again” keeps its referent.
        assert!(prompt.contains("Request that failed"));
        assert!(!prompt.contains("raw harness error"));
        assert!(prompt.ends_with("Current request:\nSend it again"));
        // Nothing left to clear: a second pass is a no-op.
        assert!(!recover(&store, &task.id, &["lost-session"]).unwrap());
    }

    #[test]
    fn recovery_leaves_a_newer_session_id_alone() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let task = task(&store);
        store.message(&task.id, "user", "Earlier request").unwrap();
        store.resume(&task.id, "newer-session").unwrap();

        assert!(!recover(&store, &task.id, &["lost-session"]).unwrap());
        let task = store.session(&task.id).unwrap();
        assert_eq!(task.resume_id.as_deref(), Some("newer-session"));
        let queued: bool = store
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM context_recovery WHERE session_id=?1)", [&task.id], |r| r.get(0))
            .unwrap();
        assert!(!queued, "a skipped recovery queues nothing");
    }

    #[test]
    fn an_id_the_failed_run_reported_itself_is_cleared_too() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let task = task(&store);
        store.message(&task.id, "user", "Earlier request").unwrap();
        store.resume(&task.id, "fresh-id-from-failed-startup").unwrap();

        assert!(recover(&store, &task.id, &["lost-session", "fresh-id-from-failed-startup"]).unwrap());
        assert_eq!(store.session(&task.id).unwrap().resume_id, None);
    }
}
