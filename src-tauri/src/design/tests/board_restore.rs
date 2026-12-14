//! Undo of a board delete restores its owner thread, placement and pins with their
//! provenance; an oversized board is never replaced without a rollback snapshot; and design
//! reads never settle a pending journal under a shared checkout hold.
use super::*;
use super::super::artboards::write_ui_restoring_unlocked;
use super::super::canvas::{delete_restorable_unlocked, DeletedBoard};
use super::super::read_lock::SHARED_HOLD_PENDING_JOURNAL;
use std::sync::mpsc;
use std::time::Duration;

/// A placed board `name` owned by `owner` (or unowned), created through the Studio write.
fn placed_board(root: &Path, name: &str, owner: Option<&str>) -> Artboard {
    with_checkout_lock(root, || {
        let html = "<p>Board</p>";
        write_ui_checked_unlocked(root, name, html, None, Some(true), Some(true), None, owner)
    })
    .unwrap()
}

fn delete_board(root: &Path, name: &str) -> DeletedBoard {
    with_checkout_lock(root, || delete_restorable_unlocked(root, name, None)).unwrap()
}

/// The Studio's undo: recreate `name` as viewed from `viewer`, presenting `token`.
fn recreate(root: &Path, name: &str, viewer: &str, token: Option<&str>) -> Artboard {
    with_checkout_lock(root, || {
        write_ui_restoring_unlocked(
            root,
            name,
            "<p>Board</p>",
            None,
            Some(true),
            Some(true),
            None,
            Some(viewer),
            token,
        )
    })
    .unwrap()
}

fn stored_placement(root: &Path, name: &str) -> Option<BoardPlacement> {
    canvas_read(root).unwrap().boards.get(name).cloned()
}

#[test]
fn undo_of_a_board_delete_restores_its_owner_placement_and_pins() {
    let t = checkout();
    placed_board(&t.0, "home.html", Some("thread-a"));
    // Move it, so the restored spot is the user's, not a fresh allocation.
    let mut moved = BTreeMap::new();
    moved.insert(
        "home.html".to_owned(),
        Some(serde_json::from_value(json!({"x": 1234, "y": 567, "group": "Flow"})).unwrap()),
    );
    canvas_save_delta(&t.0, &moved).unwrap();
    let before = stored_placement(&t.0, "home.html").unwrap();
    assert_eq!(before.session_id.as_deref(), Some("thread-a"));
    let mut agent_pin = comment("agent-pin");
    agent_pin.origin = Some(CommentOrigin::Agent);
    let mut other = comment("elsewhere");
    other.artboard = "other.html".into();
    write(&t.0, "other.html", "<p/>").unwrap();
    // Seeded as the host stores them (signed), so the agent pin's origin verifies.
    let seeded = [comment("first"), other, agent_pin.clone()];
    fs::write(
        t.0.join(DIR).join("comments.json"),
        super::super::provenance::signed_json(&t.0, &seeded),
    )
    .unwrap();

    let deleted = delete_board(&t.0, "home.html");
    assert_eq!(deleted.name, "home.html");
    // The wire shape: `{ restoreToken, comments: [{ ...comment, index, restoreToken }] }`.
    let wire = serde_json::to_value(&deleted).unwrap();
    assert_eq!(wire.as_object().unwrap().len(), 2, "{wire}");
    assert!(wire["restoreToken"].is_string());
    let pins = wire["comments"].as_array().unwrap();
    assert_eq!(
        pins.iter().map(|pin| (pin["id"].clone(), pin["index"].clone())).collect::<Vec<_>>(),
        [(json!("first"), json!(0)), (json!("agent-pin"), json!(2))]
    );
    assert!(pins.iter().all(|pin| pin["restoreToken"].is_string()));
    assert_eq!(pins[1]["origin"], "agent");
    assert!(stored_placement(&t.0, "home.html").is_none());

    // Another thread's Studio undoes it: the board comes back as thread-a's, where it stood.
    let token = wire["restoreToken"].as_str().unwrap();
    let saved = recreate(&t.0, "home.html", "thread-b", Some(token));
    assert_eq!(saved.placement.as_ref(), Some(&before));
    assert_eq!(stored_placement(&t.0, "home.html"), Some(before));
    // Then each pin, in ascending index order, with its own token.
    for pin in pins {
        mutate_comment(
            &t.0,
            serde_json::from_value(json!({
                "kind": "restore",
                "comment": pin,
                "expectedBoardModified": saved.modified,
            })).unwrap(),
        )
        .unwrap();
    }
    let restored = comments(&t.0).unwrap();
    assert_eq!(
        restored.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["first", "elsewhere", "agent-pin"]
    );
    assert_eq!(restored[2], agent_pin, "the agent pin keeps its provenance");
}

#[test]
fn board_delete_undo_refuses_to_restore_pins_to_a_replacement_at_the_same_name() {
    let t = checkout();
    placed_board(&t.0, "home.html", Some("thread-a"));
    save_comments(&t.0, &[comment("pin")]).unwrap();
    let deleted = delete_board(&t.0, "home.html");
    let restored = recreate(&t.0, "home.html", "thread-a", Some(&deleted.restore_token));
    let path = t.0.join(DIR).join("home.html");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::rename(&path, t.0.join("original.html")).unwrap();
    let replacement = placed_board(&t.0, "home.html", Some("thread-b"));
    fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    assert_ne!(restored.modified, read_snapshot(&t.0, &replacement.name).unwrap().modified);

    let err = with_checkout_lock(&t.0, || {
        delete_restorable_unlocked(&t.0, "home.html", Some(restored.modified))
    })
    .unwrap_err();
    assert!(err.contains("Artboard changed since confirmation opened."), "{err}");

    let mutation = serde_json::from_value(json!({
        "kind": "restore",
        "comment": deleted.comments[0],
        "expectedBoardModified": restored.modified,
    })).unwrap();
    let err = mutate_comment(&t.0, mutation).unwrap_err();
    assert!(err.contains("Artboard changed since it was restored."), "{err}");
    assert!(comments(&t.0).unwrap().is_empty());
}

#[test]
fn a_board_pin_token_requires_verified_recreation_of_that_board() {
    let t = checkout();
    placed_board(&t.0, "home.html", Some("thread-a"));
    let mut pin = comment("phone");
    pin.origin = None;
    pin.connect_access = Some(ConnectAccess::Full);
    fs::write(
        t.0.join(DIR).join(COMMENTS),
        provenance::signed_json(&t.0, std::slice::from_ref(&pin)),
    )
    .unwrap();
    let deleted = delete_board(&t.0, "home.html");
    let restore_pin = || serde_json::from_value(json!({
        "kind": "restore",
        "comment": deleted.comments[0],
    })).unwrap();

    // An independently created replacement with byte-for-byte identical HTML.
    recreate(&t.0, "home.html", "thread-a", None);
    assert!(mutate_comment(&t.0, restore_pin()).is_err());
    assert!(comments(&t.0).unwrap().is_empty());

    // A token for a different deletion of the same name, at the same placement.
    let replacement = delete_board(&t.0, "home.html");
    recreate(&t.0, "home.html", "thread-b", Some(&replacement.restore_token));
    assert!(mutate_comment(&t.0, restore_pin()).is_err());

    // Presenting the correct token with different HTML restores neither pins nor ownership.
    delete_board(&t.0, "home.html");
    let replacement = with_checkout_lock(&t.0, || {
        write_ui_restoring_unlocked(
            &t.0, "home.html", "<p>Different</p>", None, Some(true), Some(true),
            None, Some("thread-b"), Some(&deleted.restore_token),
        )
    })
    .unwrap();
    assert_eq!(replacement.placement.unwrap().session_id, None);
    assert!(mutate_comment(&t.0, restore_pin()).is_err());

    delete_board(&t.0, "home.html");
    recreate(&t.0, "home.html", "thread-b", Some(&deleted.restore_token));
    mutate_comment(&t.0, restore_pin()).unwrap();
    assert_eq!(comments(&t.0).unwrap(), [pin]);
}

#[test]
fn undoing_a_delete_after_an_external_case_rename_keeps_the_original_placement() {
    let t = checkout();
    placed_board(&t.0, "home.html", Some("thread-a"));
    let mut moved = BTreeMap::new();
    moved.insert(
        "home.html".to_owned(),
        Some(serde_json::from_value(json!({"x": 123, "y": 456, "group": "Flow"})).unwrap()),
    );
    canvas_save_delta(&t.0, &moved).unwrap();
    let before = stored_placement(&t.0, "home.html").unwrap();
    // Rename via an intermediate name so this also works on case-insensitive volumes.
    let design = t.0.join(DIR);
    fs::rename(design.join("home.html"), design.join("intermediate.html")).unwrap();
    fs::rename(design.join("intermediate.html"), design.join("Home.html")).unwrap();
    let deleted = delete_board(&t.0, "Home.html");
    let saved = recreate(&t.0, "Home.html", "thread-b", Some(&deleted.restore_token));
    assert_eq!(saved.placement.as_ref(), Some(&before));
    assert_eq!(stored_placement(&t.0, "Home.html"), Some(before));
    assert!(stored_placement(&t.0, "home.html").is_none());
}

#[test]
fn an_unowned_board_restores_unowned_and_no_token_keeps_the_old_behaviour() {
    let t = checkout();
    placed_board(&t.0, "loose.html", None);
    let deleted = delete_board(&t.0, "loose.html");
    let saved = recreate(&t.0, "loose.html", "thread-b", Some(&deleted.restore_token));
    assert_eq!(saved.placement.unwrap().session_id, None);

    // Without a token (or with a stale one) the viewing thread is stamped, as before.
    placed_board(&t.0, "owned.html", Some("thread-a"));
    delete_board(&t.0, "owned.html");
    let saved = recreate(&t.0, "owned.html", "thread-b", None);
    assert_eq!(saved.placement.unwrap().session_id.as_deref(), Some("thread-b"));
}

#[test]
fn a_board_token_only_restores_the_board_and_checkout_it_was_issued_for() {
    let t = checkout();
    let other = checkout();
    placed_board(&t.0, "home.html", Some("thread-a"));
    let deleted = delete_board(&t.0, "home.html");
    // Another name: ignored.
    let saved = recreate(&t.0, "away.html", "thread-b", Some(&deleted.restore_token));
    assert_eq!(saved.placement.unwrap().session_id.as_deref(), Some("thread-b"));
    // Another checkout: ignored.
    let saved = recreate(&other.0, "home.html", "thread-b", Some(&deleted.restore_token));
    assert_eq!(saved.placement.unwrap().session_id.as_deref(), Some("thread-b"));
    // A tampered token: ignored.
    let tampered = format!("{}0", deleted.restore_token);
    let saved = recreate(&t.0, "home.html", "thread-b", Some(&tampered));
    assert_eq!(saved.placement.unwrap().session_id.as_deref(), Some("thread-b"));
    // Over a board that exists again, the token never reassigns it.
    let overwritten = with_checkout_lock(&t.0, || {
        write_ui_restoring_unlocked(
            &t.0,
            "home.html",
            "<p/>",
            None,
            None,
            Some(true),
            None,
            Some("thread-c"),
            Some(&deleted.restore_token),
        )
    });
    assert!(overwritten.is_ok());
    assert_eq!(
        stored_placement(&t.0, "home.html").unwrap().session_id.as_deref(),
        Some("thread-b")
    );
}

#[test]
fn a_board_token_cannot_restore_ownership_in_a_replacement_checkout_at_the_same_path() {
    let t = checkout();
    let root = t.0.join("checkout");
    fs::create_dir(&root).unwrap();
    placed_board(&root, "home.html", Some("original-owner"));
    let deleted = delete_board(&root, "home.html");
    fs::rename(&root, t.0.join("original")).unwrap();
    fs::create_dir(&root).unwrap();

    let saved = recreate(&root, "home.html", "current-thread", Some(&deleted.restore_token));
    assert_eq!(
        saved.placement.unwrap().session_id.as_deref(),
        Some("current-thread")
    );
}

#[test]
fn a_board_too_large_to_snapshot_is_never_replaced() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    let file = t.0.join(DIR).join("home.html");
    let huge = vec![b'x'; MAX_ARTBOARD as usize + 1];
    fs::write(&file, &huge).unwrap();
    // The Studio's unplaced overwrite (no expected revision), through the rollback path.
    let error = with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(&t.0, "home.html", "<p>New</p>", None, None, None, None, None)
    })
    .unwrap_err();
    assert_eq!(error, oversized_previous_board("home.html"));
    assert!(error.contains("larger than 512 KiB"), "{error}");
    assert_eq!(fs::read(&file).unwrap(), huge, "the oversized board was left as it was");
}

/// A design folder with a delete of `hero.html` pending in its journal, as a crash leaves it.
fn pending_journal_fixture() -> (Temp, PathBuf) {
    let t = round9_delete_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    pending_delete(&dir, &[]).unwrap();
    let journal = dir.recovery_path().unwrap();
    let pending: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let quarantine = pending["delete"]["quarantine"].as_str().unwrap();
    dir.rename_file("hero.html", quarantine).unwrap();
    (t, journal)
}

#[test]
fn concurrent_shared_readers_over_a_pending_journal_settle_it_only_under_the_exclusive_lock() {
    let (t, journal) = pending_journal_fixture();
    let root = t.0.as_path();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (inside_tx, inside_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        // A raw shared hold stays open, so every reader below gets its own shared hold too.
        let holder = scope.spawn(move || {
            crate::checkout::with_checkout_read_lock(root, || {
                inside_tx.send(()).unwrap();
                let _ = release_rx.recv();
                Ok(())
            })
        });
        inside_rx.recv().unwrap();
        let inspect = scope.spawn(move || {
            tool(root, "pandacode_design_inspect", &json!({"name": "home", "mode": "html"}))
        });
        let comments = scope.spawn(move || tool(root, "pandacode_design_comments", &json!({})));
        let system = scope.spawn(move || system_read(root));
        let boards = scope.spawn(move || list(root));
        std::thread::sleep(Duration::from_millis(300));
        // None replays the journal beside the others: each waits for the exclusive lock.
        for (what, done) in [
            ("inspect", inspect.is_finished()),
            ("comments", comments.is_finished()),
            ("system read", system.is_finished()),
            ("IPC list", boards.is_finished()),
        ] {
            assert!(!done, "{what} settled a journal under a shared hold");
        }
        assert!(journal.exists());
        release_tx.send(()).unwrap();
        holder.join().unwrap().unwrap();
        inspect.join().unwrap().unwrap();
        let listed = comments.join().unwrap().unwrap();
        // The settled delete (its journal held no comment update) left both pins.
        let ids: Vec<_> = listed["comments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, ["hero-comment", "other-comment"]);
        system.join().unwrap().unwrap();
        let names: Vec<_> = boards.join().unwrap().unwrap().into_iter().map(|b| b.name).collect();
        assert_eq!(names, ["home.html"]);
    });
    assert!(!journal.exists());
}

#[test]
fn two_shared_readers_racing_over_a_pending_journal_both_succeed() {
    let (t, journal) = pending_journal_fixture();
    let root = t.0.as_path();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..2)
            .map(|_| {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    list(root)
                })
            })
            .collect();
        for reader in readers {
            let boards = reader.join().unwrap().unwrap();
            let names: Vec<_> = boards.into_iter().map(|b| b.name).collect();
            assert_eq!(names, ["home.html"]);
        }
    });
    assert!(!journal.exists());
}

#[test]
fn a_raw_shared_hold_refuses_a_pending_journal_instead_of_settling_it() {
    let (t, journal) = pending_journal_fixture();
    let root = t.0.as_path();
    let refused = crate::checkout::with_checkout_read_lock(root, || {
        super::super::artboards::list_unlocked(root)
    });
    assert_eq!(refused.unwrap_err(), SHARED_HOLD_PENDING_JOURNAL);
    assert!(journal.exists(), "the shared hold left the journal alone");
    // The design read path reroutes to the exclusive lock and settles it.
    assert_eq!(list(root).unwrap().len(), 1);
    assert!(!journal.exists());
}
