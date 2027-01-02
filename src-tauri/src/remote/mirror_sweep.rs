//! A failed remote start's fresh mirror row: deleted at once ([`drop_unstarted`]), or, when the
//! deletion is refused, at the next restart (`storage::sql::DELETE_UNSTARTED_COPIES_SQL`, which says
//! which rows that removes and why). One that holds something of the user's is kept as a local task.
use super::lock;
use crate::{storage::Store, AppState, Result};

/// Deletes a mirror row that never got its host task, if `Store::unstarted_copy` allows it (the
/// rule restart cleanup also uses). `start_turn` marked it running, which `task_deletion` refuses;
/// that guard is for local work, which this row never had, so its turn is ended first. A row the
/// rule keeps (it holds a message or a queued follow-up, say) becomes an idle local task with
/// `error` in its transcript (`Store::keep_unstarted`). Every other deletion guard still applies.
/// If one refuses (PandaCode closing, say), the row gets its status back, so it is not an idle task
/// that looks finished, and the next restart's cleanup removes it.
pub(super) fn drop_unstarted(state: &AppState, local: &str, error: &str) -> Result<Vec<String>> {
    let ended = {
        let store = lock(state)?;
        let status: String = store.db.query_row("SELECT status FROM sessions WHERE id=?1", [local], |r| r.get(0)).map_err(|e| e.to_string())?;
        let rows = store
            .db
            .execute("UPDATE sessions SET status='idle' WHERE id=?1 AND remote_device IS NOT NULL AND remote_session IS NULL AND status IN ('running','waiting')", [local])
            .map_err(|e| e.to_string())?;
        (rows != 0).then_some(status)
    };
    let refused = match crate::task_deletion::delete_state_if(state, local, |store| store.unstarted_copy(local)) {
        Ok(Some(deleted)) => return Ok(deleted.deleted_session_ids),
        Ok(None) => {
            // A task that ran there but could not be saved here, or may have run, says so itself.
            let shown = if error.starts_with(super::starts::STARTED_ON) || error.ends_with(super::starts::CHECK_THERE) { error.to_owned() } else { format!("This task could not start on the other computer: {error}") };
            return lock(state)?.keep_unstarted(local, &shown).map(|()| Vec::new());
        }
        Err(refused) => refused,
    };
    if let Some(status) = ended {
        let restored = lock(state).and_then(|store| {
            store.db.execute("UPDATE sessions SET status=?2 WHERE id=?1 AND status='idle' AND remote_session IS NULL", [local, &status]).map_err(|e| e.to_string())
        });
        if let Err(restore) = restored {
            eprintln!("PandaCode Connect: could not restore task {local}'s status after its deletion was refused: {restore}");
        }
    }
    Err(refused)
}

/// The task whose queue holds the follow-ups typed while a start ran: the draft it was sent from,
/// which is the row itself when the start reused it. None when there was no draft.
pub(super) fn queue_owner<'a>(local: &'a str, draft: Option<&'a str>, created: bool) -> Option<&'a str> {
    if created { draft } else { Some(local) }
}

/// Whether a start's row has follow-ups of its own: if the start fails, it is kept as a local task.
pub(super) fn has_queue(store: &Store, local: &str) -> bool {
    store.db.query_row("SELECT EXISTS(SELECT 1 FROM queued_messages WHERE session_id=?1)", [local], |r| r.get(0)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::super::{abandon, mirror_row, Launch};
    use crate::{storage::Store, AppState};
    use std::collections::HashMap;
    use std::sync::{atomic::AtomicU8, Arc, Mutex};

    const FAILED: &str = "Could not fetch from GitHub: timed out";
    const SHOWN: &str = "This task could not start on the other computer: Could not fetch from GitHub: timed out";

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
        assert_eq!(abandon(&state, &local, true, FAILED), vec![local.clone()], "it reports the deleted row");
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
            abandon(&state, &local, true, FAILED);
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

    /// A New task's worktree draft and the copy a start made of it.
    fn started(state: &AppState, project: &str) -> (String, String) {
        let store = state.store.lock().unwrap();
        let draft = worktree_draft(&store, project);
        let local = copy_of(&store, project, &draft);
        (draft, local)
    }

    /// The lost reply answers `pending` (`start_linked` is false) and changes nothing; the window
    /// waits, so the start's failure or cancel, heard later, deletes the copy.
    #[test]
    fn a_lost_reply_then_a_failure_or_cancel_deletes_the_copy() {
        for outcome in [FAILED, crate::remote::start::CANCELLED] {
            let (state, project) = crate::concurrent_task_tests::test_state();
            let (draft, local) = started(&state, &project);
            let start = super::super::PendingStart { device: "host".into(), start_id: "s1".into(), draft: Some(draft.clone()), created: true, busy: true, ..Default::default() };
            let mut viewer = super::super::Viewer::default();
            viewer.starts.insert(local.clone(), start);
            let lost = super::super::after_start(&mut viewer, &local, "s1", Err(crate::remote::client::TIMED_OUT.into()));
            assert_eq!(lost, super::super::AfterStart::Lost);
            assert!(!state.store.lock().unwrap().start_linked(&local).unwrap(), "the reply says pending");
            assert_eq!(abandon(&state, &local, true, outcome), vec![local.clone()]);
            let store = state.store.lock().unwrap();
            assert!(store.session(&local).is_err(), "no empty task is left");
            assert!(store.session(&draft).unwrap().draft, "the draft stays, its prompt with it");
        }
    }

    #[test]
    fn a_lost_reply_that_links_is_a_task() {
        let (state, project) = crate::concurrent_task_tests::test_state();
        let (_, local) = started(&state, &project);
        super::super::attach(&state, &local, "h1", None).unwrap();
        assert!(state.store.lock().unwrap().start_linked(&local).unwrap());
        assert!(abandon(&state, &local, true, FAILED).is_empty(), "a late failure changes nothing");
        let store = state.store.lock().unwrap();
        assert!(store.session(&local).unwrap().remote_device.is_some());
        assert!(!super::has_queue(&store, &local));
    }

    /// `(remote_device, remote_session, marker, draft, status)`.
    fn row(store: &Store, id: &str) -> (Option<String>, Option<String>, i64, bool, String) {
        store.db.query_row("SELECT remote_device,remote_session,remote_start_copy,draft,status FROM sessions WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap()
    }

    #[test]
    fn a_kept_copy_is_a_local_task_with_its_error_also_after_a_restart() {
        let path = temp_db();
        let (queued, answered) = {
            let (state, project) = state_at(&path);
            let (_, queued) = started(&state, &project);
            let (_, answered) = started(&state, &project);
            {
                let store = state.store.lock().unwrap();
                store.db.execute("INSERT INTO queued_messages(id,session_id,position,text,created_at,updated_at) VALUES('q1',?1,0,'and then',1,1)", [&queued]).unwrap();
                store.message(&answered, "user", "hi").unwrap();
            }
            assert!(abandon(&state, &queued, true, FAILED).is_empty(), "nothing deleted");
            assert!(abandon(&state, &answered, true, FAILED).is_empty(), "nothing deleted");
            assert!(abandon(&state, &queued, true, FAILED).is_empty(), "a repeat adds no second error");
            let store = state.store.lock().unwrap();
            assert!(super::has_queue(&store, &queued) && !super::has_queue(&store, &answered));
            (queued, answered)
        };
        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            for (id, messages) in [(&queued, vec![("error", SHOWN)]), (&answered, vec![("user", "hi"), ("error", SHOWN)])] {
                // A queue it kept was meant for the other computer.
                assert_eq!(row(&store, id), (None, (id == &queued).then(|| "unstarted".into()), 0, false, "idle".into()));
                let saved = store.messages(id, None).unwrap();
                assert_eq!(saved.iter().map(|m| (m.role.as_str(), m.content.as_str())).collect::<Vec<_>>(), messages);
            }
            let follow_up: String = store.db.query_row("SELECT text FROM queued_messages WHERE session_id=?1", [&queued], |r| r.get(0)).unwrap();
            assert_eq!(follow_up, "and then");
        }
        remove_db(&path);
    }

    /// An older build opens the database mid-start, makes the marked copy a draft again without
    /// clearing its marker, and then reuses it for another start: it is the user's row now.
    #[test]
    fn a_copy_an_older_build_reused_is_not_deleted() {
        let path = temp_db();
        let (reused, orphan) = {
            let (state, project) = state_at(&path);
            let (_, reused) = started(&state, &project);
            let (_, orphan) = started(&state, &project);
            let store = state.store.lock().unwrap();
            let marked = |id: &str| store.db.query_row("SELECT remote_start_copy=last_prompt_at AND remote_start_copy>0 FROM sessions WHERE id=?1", [id], |r| r.get::<_, bool>(0)).unwrap();
            assert!(marked(&reused) && marked(&orphan));
            // The older build's own statements: its restart reset, then its `mirror_row` and `start_turn`.
            store.db.execute("UPDATE sessions SET remote_device=NULL,status='idle',draft=1 WHERE id=?1", [&reused]).unwrap();
            store.db.execute("UPDATE sessions SET remote_device='host',remote_session=NULL,draft=0,status='running',last_prompt_at=last_prompt_at+1 WHERE id=?1", [&reused]).unwrap();
            assert!(!store.unstarted_copy(&reused).unwrap() && store.unstarted_copy(&orphan).unwrap());
            (reused, orphan)
        };
        let store = Store::open(&path).unwrap();
        assert_eq!(row(&store, &reused), (None, None, 0, true, "idle".into()), "a draft again");
        assert!(store.session(&orphan).is_err(), "a copy nobody reused still goes");
        drop(store);
        remove_db(&path);
    }

    /// Follow-ups queued while a start ran are under its draft, whichever row the start made.
    #[test]
    fn a_failed_start_holds_its_drafts_queue() {
        assert_eq!(super::queue_owner("copy", Some("draft"), true), Some("draft"));
        assert_eq!(super::queue_owner("draft", Some("draft"), false), Some("draft"));
        assert_eq!(super::queue_owner("copy", None, true), None);
        let source = include_str!("mirror.rs");
        let body = &source[source.find("\nfn not_started(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        for hold in ["hold_queue(app, draft, hold)", "hold_queue(app, local, hold)"] {
            assert!(body.find(hold).unwrap() < body.find("abandon(state").unwrap(), "held before the row is idle: {hold}");
        }
        let ended = &source[source.find("\nfn end_failed(").unwrap()..];
        assert!(ended.find("not_started(").unwrap() < ended.find(".viewer.end(").unwrap(), "pending until its queue is held");
    }

    /// A draft is swept at the next launch, listed nowhere: one with follow-ups becomes a task.
    #[test]
    fn a_draft_with_queued_follow_ups_survives_a_restart_as_a_task() {
        let path = temp_db();
        let (worktree, reused, empty) = {
            let (state, project) = state_at(&path);
            let store = state.store.lock().unwrap();
            let worktree = worktree_draft(&store, &project);
            let reused = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            store.mark_draft(&reused).unwrap();
            let launch = Launch { device: "host".into(), project_id: project.clone(), provider: "claude".into(), model: "sonnet".into(), draft: Some(reused.clone()), ..Default::default() };
            assert!(!mirror_row(&store, &launch).unwrap().1);
            let empty = worktree_draft(&store, &project);
            for (id, task) in [("q1", &worktree), ("q2", &reused)] {
                store.db.execute("INSERT INTO queued_messages(id,session_id,position,text,created_at,updated_at) VALUES(?1,?2,0,'and then',1,1)", [id, task]).unwrap();
            }
            (worktree, reused, empty)
        };
        let store = Store::open(&path).unwrap();
        store.discard_empty_drafts_before(i64::MAX).unwrap();
        for id in [&worktree, &reused] {
            let task = store.session(id).unwrap();
            assert_eq!((task.draft, task.remote_device.is_none(), task.status.as_str()), (false, true, "idle"));
            let left: i64 = store.db.query_row("SELECT COUNT(*) FROM queued_messages WHERE session_id=?1", [id], |r| r.get(0)).unwrap();
            assert_eq!(left, 1);
        }
        assert!(store.session(&empty).is_err(), "an empty draft is still swept");
        drop(store);
        remove_db(&path);
    }

    fn queued(store: &Store, id: &str) -> Vec<String> {
        crate::message_queue::list(store, Some(id)).unwrap().into_iter().map(|entry| entry.text).collect()
    }

    /// Follow-ups of a start a quit cut off, of one that failed before, and of a linked draft, however often
    /// PandaCode restarts: `serve`'s boot drain never sends them here by itself.
    #[test]
    fn follow_ups_for_another_computer_never_run_here_after_restarts() {
        use crate::headless::claim_next_queued;
        let path = temp_db();
        let (state, project) = state_at(&path);
        let add = |state: &AppState, id: &str, text: &str| crate::message_queue::add(&state.store.lock().unwrap(), id, text, &serde_json::json!([])).unwrap().id;
        let (cut_off, linked, mirror, orphan, reused, kept, ordinary) = {
            let store = state.store.lock().unwrap();
            let draft = || worktree_draft(&store, &project);
            let (cut_off, linked, orphan) = (draft(), draft(), draft());
            copy_of(&store, &project, &cut_off);
            let (mirror, gone) = (copy_of(&store, &project, &linked), copy_of(&store, &project, &orphan));
            let reused = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            store.mark_draft(&reused).unwrap();
            let launch = Launch { device: "host".into(), project_id: project.clone(), provider: "claude".into(), model: "sonnet".into(), draft: Some(reused.clone()), ..Default::default() };
            assert!(!mirror_row(&store, &launch).unwrap().1);
            let kept = copy_of(&store, &project, &draft());
            let ordinary = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            drop(store);
            super::super::attach(&state, &mirror, "h1", Some(&linked)).unwrap();
            super::super::attach(&state, &gone, "h2", Some(&orphan)).unwrap();
            state.store.lock().unwrap().db.execute("DELETE FROM sessions WHERE id=?1", [&gone]).unwrap();
            (cut_off, linked, mirror, orphan, reused, kept, ordinary)
        };
        add(&state, &mirror, "first");
        for id in [&cut_off, &linked, &orphan, &reused, &kept, &ordinary] {
            add(&state, id, "late");
        }
        // This one failed while PandaCode ran.
        assert!(abandon(&state, &kept, true, FAILED).is_empty());
        assert!(claim_next_queued(&state, &kept, false).is_none());
        assert!(!state.store.lock().unwrap().start_linked(&kept).unwrap(), "a mark is no host task");
        drop(state);

        let reopen = || {
            let state = AppState { store: Arc::new(Mutex::new(Store::open(&path).unwrap())), agents: Default::default(), terminals: Default::default(), shutdown: AtomicU8::new(0) };
            state.store.lock().unwrap().discard_empty_drafts_before(i64::MAX).unwrap();
            state
        };
        for _ in 0..2 {
            let state = reopen();
            for id in [&cut_off, &orphan, &reused, &kept] {
                assert!(claim_next_queued(&state, id, false).is_none());
                let store = state.store.lock().unwrap();
                assert_eq!(queued(&store, id), ["late"]);
                assert!(!store.session(id).unwrap().draft, "listed, so its queue can be seen");
            }
            let store = state.store.lock().unwrap();
            assert_eq!(queued(&store, &mirror), ["first", "late"]);
            assert!(store.session(&linked).is_err(), "an empty draft now");
        }

        let state = reopen();
        assert_eq!(claim_next_queued(&state, &ordinary, false).unwrap().text, "late", "a queue of this computer drains");
        // The window's own dispatch is refused, the user's Resume or Send now is not.
        let take = |id: &str, resume: bool| {
            let store = state.store.lock().unwrap();
            let first = crate::message_queue::list(&store, Some(id)).unwrap().remove(0).id;
            crate::message_queue::take_here(&store, &first, resume)
        };
        for id in [&cut_off, &reused] {
            assert!(take(id, false).is_err());
            assert_eq!(take(id, true).unwrap().text, "late");
            add(&state, id, "next");
            assert_eq!(claim_next_queued(&state, id, false).unwrap().text, "next");
        }
        // Its task runs elsewhere already, so Resume doesn't either; a message sent in the task itself does.
        assert!(take(&orphan, true).is_err());
        for id in [&orphan, &kept] {
            state.store.lock().unwrap().message(id, "user", "Run it here").unwrap();
            assert_eq!(claim_next_queued(&state, id, false).unwrap().text, "late");
        }
        drop(state);
        remove_db(&path);
    }

    /// A task that `PUBLISH_QUEUED_DRAFTS_SQL` listed for its follow-ups can be sent to a computer again: they
    /// are still for that computer, however that start and the ones after it end.
    #[test]
    fn a_second_send_never_lets_follow_ups_run_here() {
        use crate::headless::claim_next_queued;
        let path = temp_db();
        let (state, project) = state_at(&path);
        let add = |state: &AppState, id: &str, text: &str| crate::message_queue::add(&state.store.lock().unwrap(), id, text, &serde_json::json!([])).unwrap();
        let send = |state: &AppState, from: &str| copy_of(&state.store.lock().unwrap(), &project, from);
        let refused = |state: &AppState, id: &str, left: &[&str]| {
            assert!(claim_next_queued(state, id, false).is_none());
            let store = state.store.lock().unwrap();
            assert!(store.queue_elsewhere(id).unwrap());
            assert_eq!(queued(&store, id), left);
            assert!(crate::message_queue::list(&store, Some(id)).unwrap().iter().all(|entry| entry.elsewhere), "the window says so");
        };
        let source = worktree_draft(&state.store.lock().unwrap(), &project);
        send(&state, &source);
        add(&state, &source, "late");
        drop(state);
        let reopen = || AppState { store: Arc::new(Mutex::new(Store::open(&path).unwrap())), agents: Default::default(), terminals: Default::default(), shutdown: AtomicU8::new(0) };

        let state = reopen();
        assert!(!state.store.lock().unwrap().session(&source).unwrap().draft, "listed as a task");
        let copy = send(&state, &source);
        assert_eq!(abandon(&state, &copy, true, FAILED), [copy]);
        refused(&state, &source, &["late"]);
        drop(state);
        let state = reopen();
        refused(&state, &source, &["late"]);
        // Resumed here with nothing sent, then sent there again and cut off by a quit.
        state.store.lock().unwrap().run_queue_here(&source).unwrap();
        send(&state, &source);
        drop(state);
        let state = reopen();
        refused(&state, &source, &["late"]);

        // This one links: its row gets the queue, and a later entry is not for this computer either.
        // Because `source` was published (`draft = 0`) with zero local user messages, reopening delivers
        // that late follow-up to `mirror` as well.
        let mirror = send(&state, &source);
        super::super::attach(&state, &mirror, "h1", Some(&source)).unwrap();
        assert_eq!(queued(&state.store.lock().unwrap(), &mirror), ["late"]);
        add(&state, &source, "later");
        refused(&state, &source, &["later"]);
        drop(state);
        let state = reopen();
        {
            let store = state.store.lock().unwrap();
            assert!(!store.session(&source).unwrap().draft);
            assert!(queued(&store, &source).is_empty(), "late follow-up moved to mirror on reopen");
            assert_eq!(queued(&store, &mirror), ["late", "later"]);
        }

        // Once the published source has a local user message, its queue stays local on reopen.
        state.store.lock().unwrap().message(&source, "user", "Use this worktree here").unwrap();
        add(&state, &source, "local-later");
        drop(state);
        let state = reopen();
        {
            let store = state.store.lock().unwrap();
            assert_eq!(queued(&store, &source), ["local-later"]);
            assert_eq!(queued(&store, &mirror), ["late", "later"]);
        }

        // A reused draft's queue is marked as soon as its start fails, not at the next restart.
        let reused = state.store.lock().unwrap().create_session(&project, "claude", "sonnet", "full").unwrap().id;
        state.store.lock().unwrap().mark_draft(&reused).unwrap();
        let launch = Launch { device: "host".into(), project_id: project.clone(), provider: "claude".into(), model: "sonnet".into(), draft: Some(reused.clone()), ..Default::default() };
        assert!(!mirror_row(&state.store.lock().unwrap(), &launch).unwrap().1);
        add(&state, &reused, "late");
        assert!(abandon(&state, &reused, false, FAILED).is_empty());
        refused(&state, &reused, &["late"]);
        state.store.lock().unwrap().run_queue_here(&reused).unwrap();
        assert!(!claim_next_queued(&state, &reused, false).unwrap().elsewhere, "the user's Resume runs it here");
        drop(state);
        remove_db(&path);
    }

    /// A worktree draft's start is stored under a row the window has not heard of.
    #[test]
    fn a_start_is_found_by_its_start_id_or_its_row() {
        let start = |start_id: &str| super::super::PendingStart { device: "host".into(), start_id: start_id.into(), draft: Some("draft".into()), created: true, busy: true, ..Default::default() };
        let mut viewer = super::super::Viewer::default();
        viewer.starts.insert("copy".into(), start("draft.1"));
        viewer.starts.insert("other".into(), start("other.1"));
        let find = |local: &str, id: Option<&str>| super::super::start_row(&viewer, local, id);
        assert_eq!(find("draft", Some("draft.1")).as_deref(), Some("copy"));
        assert_eq!(find("copy", None).as_deref(), Some("copy"));
        assert_eq!(find("copy", Some("gone")).as_deref(), Some("copy"));
        assert_eq!(find("draft", None), None);
        assert_eq!(find("draft", Some("gone")), None);
    }

    #[tokio::test]
    async fn linking_is_tried_again_and_then_given_up() {
        for (failures, outcome, calls) in [(0, Ok(()), 1), (2, Ok(()), 3), (99, Err("disk full".to_string()), super::super::LINK_TRIES)] {
            let mut tried = 0;
            let link = || {
                tried += 1;
                if tried > failures { Ok(()) } else { Err("disk full".to_string()) }
            };
            assert_eq!(super::super::try_link(link, std::time::Duration::ZERO).await, outcome);
            assert_eq!(tried, calls);
        }
    }

    /// The reply of a failed `task.start` carries only text; the window still learns why.
    #[test]
    fn a_failure_reply_names_its_reason() {
        let frame = |error: &str| {
            let (text, reason) = super::super::start_error("dev-unnamed", error.into());
            super::super::failed_frame("dev-unnamed", "s1", &text, reason)
        };
        let signed_out = frame("GitHub isn't signed in on AX42 for the user PandaCode runs as (agent). forged");
        assert_eq!((signed_out["reason"].as_str(), signed_out["fromReply"].as_bool()), (Some("gh_signed_out"), Some(true)));
        assert!(!signed_out["detail"].as_str().unwrap().contains("forged"), "never the host's text");
        assert_eq!(frame("please run:  gh auth login")["reason"], "gh_host_outdated");
        assert!(frame(FAILED)["reason"].is_null());
    }

    #[test]
    fn a_restart_whose_cleanup_fails_still_opens_and_makes_the_copy_a_draft() {
        let path = temp_db();
        let local = {
            let (state, project) = state_at(&path);
            let (_, local) = started(&state, &project);
            state.store.lock().unwrap().db.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
            local
        };
        let store = Store::open(&path).expect("a failed cleanup never stops PandaCode opening");
        assert_eq!(row(&store, &local), (None, None, 0, true, "idle".into()));
        drop(store);
        remove_db(&path);
    }
}
