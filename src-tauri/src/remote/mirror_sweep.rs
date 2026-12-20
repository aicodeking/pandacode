//! A failed remote start's fresh mirror row: deleted at once ([`drop_unstarted`]), or, when the
//! deletion is refused, at the next restart (`storage::sql::DELETE_UNSTARTED_COPIES_SQL`, which says
//! which rows that removes and why).
use super::lock;
use crate::{AppState, Result};

/// Deletes a mirror row that never got its host task, if `Store::unstarted_copy` allows it (the
/// rule restart cleanup also uses). `start_turn` marked it running, which `task_deletion` refuses;
/// that guard is for local work, which this row never had, so its turn is ended first. A row the
/// rule keeps (the window adopted it, or it holds a queued follow-up) stays, idle, and shows its
/// error. Every other deletion guard still applies. If one refuses (PandaCode closing, say), the
/// row gets its status back, so it is not an idle task that looks finished, and the next restart's
/// cleanup removes it.
pub(super) fn drop_unstarted(state: &AppState, local: &str) -> Result<Vec<String>> {
    let ended = {
        let store = lock(state)?;
        let status: String = store.db.query_row("SELECT status FROM sessions WHERE id=?1", [local], |r| r.get(0)).map_err(|e| e.to_string())?;
        let rows = store
            .db
            .execute("UPDATE sessions SET status='idle' WHERE id=?1 AND remote_device IS NOT NULL AND remote_session IS NULL AND status IN ('running','waiting')", [local])
            .map_err(|e| e.to_string())?;
        (rows != 0).then_some(status)
    };
    let error = match crate::task_deletion::delete_state_if(state, local, |store| store.unstarted_copy(local)) {
        Ok(deleted) => return Ok(deleted.map(|deleted| deleted.deleted_session_ids).unwrap_or_default()),
        Err(error) => error,
    };
    if let Some(status) = ended {
        let restored = lock(state).and_then(|store| {
            store.db.execute("UPDATE sessions SET status=?2 WHERE id=?1 AND status='idle' AND remote_session IS NULL", [local, &status]).map_err(|e| e.to_string())
        });
        if let Err(restore) = restored {
            eprintln!("PandaCode Connect: could not restore task {local}'s status after its deletion was refused: {restore}");
        }
    }
    Err(error)
}

/// The window took a start's row as its task before the start settled (its reply was lost): from
/// now on a failure keeps it, idle with its error, instead of deleting it.
pub(super) fn adopt(state: &AppState, local: &str) {
    if let Err(error) = lock(state).and_then(|store| store.adopt_start_copy(local)) {
        eprintln!("PandaCode Connect: could not keep task {local} whose start reply was lost: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::{abandon, mirror_row, Launch};
    use crate::{storage::Store, AppState};
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicU8, Arc, Mutex};

    fn state_at(path: &std::path::Path) -> (AppState, String) {
        let store = Store::open(path).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap().id;
        let state = AppState { store: Arc::new(Mutex::new(store)), agents: Arc::new(Mutex::new(HashMap::new())), terminals: Arc::new(Mutex::new(HashMap::new())), shutdown: AtomicU8::new(0) };
        (state, project)
    }

    fn temp_db() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("pandacode-mirror-sweep-{}.sqlite3", uuid::Uuid::new_v4()))
    }

    fn remove_db(path: &std::path::Path) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    /// A New task draft with its own worktree, as the window keeps it while a start runs.
    fn worktree_draft(store: &Store, project: &str) -> String {
        let draft = store.create_session(project, "claude", "sonnet", "full").unwrap().id;
        store.mark_draft(&draft).unwrap();
        store.attach_worktree(&draft, &std::env::temp_dir(), "pandacode/x").unwrap();
        draft
    }

    /// The fresh row `mirror_row` makes for a start from `draft`.
    fn copy_of(store: &Store, project: &str, draft: &str) -> String {
        let launch = Launch { device: "host".into(), project_id: project.into(), provider: "claude".into(), model: "sonnet".into(), draft: Some(draft.into()), ..Default::default() };
        let (local, created) = mirror_row(store, &launch).unwrap();
        assert!(created && local != draft, "a worktree draft gets a fresh mirror row");
        local
    }

    #[test]
    fn a_failed_start_from_a_worktree_draft_leaves_no_orphan_row() {
        let (state, project) = crate::concurrent_task_tests::test_state();
        let (draft, local) = {
            let store = state.store.lock().unwrap();
            let draft = worktree_draft(&store, &project);
            let local = copy_of(&store, &project, &draft);
            assert_eq!(store.session(&local).unwrap().status, "running");
            (draft, local)
        };
        assert_eq!(abandon(&state, &local, true), vec![local.clone()], "it reports the deleted row");
        let store = state.store.lock().unwrap();
        assert!(store.session(&local).is_err(), "the row the start made is gone");
        let kept = store.session(&draft).unwrap();
        assert!(kept.draft && kept.worktree_path.is_some() && kept.remote_device.is_none(), "the draft is untouched");
    }

    #[test]
    fn a_failed_start_orphan_is_gone_after_a_restart() {
        let path = temp_db();
        let (orphan, legacy, answered, linked, reused) = {
            let (state, project) = state_at(&path);
            let store = state.store.lock().unwrap();
            let draft = worktree_draft(&store, &project);
            // A marked fresh copy: running, unlinked, empty.
            let orphan = copy_of(&store, &project, &draft);
            // An older build's copy carries no marker: it keeps the reset.
            let legacy = copy_of(&store, &project, &draft);
            store.db.execute("UPDATE sessions SET remote_start_copy=0 WHERE id=?1", [&legacy]).unwrap();
            // A marked copy with one message: it is a conversation.
            let answered = copy_of(&store, &project, &draft);
            store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES (?1,'user','hi',1)", [&answered]).unwrap();
            // A marked copy that got its host task: the link clears the marker.
            let linked = copy_of(&store, &project, &draft);
            super::super::link(&store, &linked, "h1").unwrap();
            // A reused New task draft sent 6 s after it was made, in a project with a worktree
            // draft: the window keeps its typed text under its own id, the only copy of the prompt.
            let reused = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            store.mark_draft(&reused).unwrap();
            let launch = Launch { device: "host".into(), project_id: project.clone(), provider: "claude".into(), model: "sonnet".into(), draft: Some(reused.clone()), ..Default::default() };
            assert_eq!(mirror_row(&store, &launch).unwrap(), (reused.clone(), false));
            store.db.execute("UPDATE sessions SET last_prompt_at=created_at+6000 WHERE id=?1", [&reused]).unwrap();
            (orphan, legacy, answered, linked, reused)
        };
        let store = Store::open(&path).unwrap();
        assert!(store.session(&orphan).is_err(), "the marked copy is gone");
        let legacy = store.session(&legacy).unwrap();
        assert_eq!((legacy.remote_device.is_none(), legacy.draft), (true, true), "an unmarked copy is a draft again");
        let answered = store.session(&answered).unwrap();
        assert_eq!((answered.remote_device.is_none(), answered.status.as_str(), answered.draft), (true, "idle", false), "a row with a message stays, put back");
        let link: (Option<String>, i64) = store.db.query_row("SELECT remote_session,remote_start_copy FROM sessions WHERE id=?1", [&linked], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(link, (Some("h1".into()), 0), "a linked row stays, its marker cleared");
        let reused = store.session(&reused).unwrap();
        assert_eq!((reused.remote_device.is_none(), reused.draft), (true, true), "the reused draft is a draft again");
        drop(store);
        remove_db(&path);
    }

    #[test]
    fn a_row_whose_deletion_is_refused_while_closing_goes_at_the_next_restart() {
        let path = temp_db();
        let (draft, local) = {
            let (state, project) = state_at(&path);
            let (draft, local) = {
                let store = state.store.lock().unwrap();
                let draft = worktree_draft(&store, &project);
                (draft.clone(), copy_of(&store, &project, &draft))
            };
            state.shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
            abandon(&state, &local, true);
            let store = state.store.lock().unwrap();
            let left = store.session(&local).expect("PandaCode closing refuses the deletion");
            assert_eq!(left.status, "running", "its status is back, not an idle task that looks finished");
            (draft, local)
        };
        let store = Store::open(&path).unwrap();
        assert!(store.session(&local).is_err(), "the restart removes it");
        assert!(store.session(&draft).unwrap().draft, "the draft it came from stays");
        drop(store);
        remove_db(&path);
    }

    #[test]
    fn a_lost_reply_then_a_failure_keeps_the_adopted_row_idle() {
        let path = temp_db();
        let local = {
            let (state, project) = state_at(&path);
            let local = {
                let store = state.store.lock().unwrap();
                let draft = worktree_draft(&store, &project);
                copy_of(&store, &project, &draft)
            };
            // The reply was lost: `start` returned the row and the window selected it.
            super::adopt(&state, &local);
            // Later `resume_start` hears the start failed.
            assert!(abandon(&state, &local, true).is_empty(), "nothing deleted");
            let store = state.store.lock().unwrap();
            let kept = store.session(&local).expect("the adopted row stays");
            assert_eq!((kept.status.as_str(), kept.remote_device.map(|device| device.id).as_deref()), ("idle", Some("host")), "idle, not running, still showing its start");
            local
        };
        let store = Store::open(&path).unwrap();
        assert_eq!(store.session(&local).unwrap().status, "idle", "a restart keeps it too");
        drop(store);
        remove_db(&path);
    }

    #[test]
    fn a_copy_with_a_queued_follow_up_is_kept_at_failure_and_restart() {
        let path = temp_db();
        let local = {
            let (state, project) = state_at(&path);
            let local = {
                let store = state.store.lock().unwrap();
                let draft = worktree_draft(&store, &project);
                let local = copy_of(&store, &project, &draft);
                store.db.execute("INSERT INTO queued_messages(id,session_id,position,text,created_at,updated_at) VALUES('q1',?1,0,'and then',1,1)", [&local]).unwrap();
                local
            };
            assert!(abandon(&state, &local, true).is_empty(), "nothing deleted");
            assert_eq!(state.store.lock().unwrap().session(&local).unwrap().status, "idle");
            local
        };
        let store = Store::open(&path).unwrap();
        assert!(store.session(&local).is_ok(), "a restart keeps it");
        let queued: String = store.db.query_row("SELECT text FROM queued_messages WHERE session_id=?1", [&local], |r| r.get(0)).unwrap();
        assert_eq!(queued, "and then", "and its queued follow-up");
        drop(store);
        remove_db(&path);
    }
}
