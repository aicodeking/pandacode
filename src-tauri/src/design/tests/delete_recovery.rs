//! Interrupted deletes and exclusive publication: recovery, rollbacks and queued agent writes.
use super::*;

#[test]
fn design_reads_leave_a_checkout_without_recovery_state_untouched() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let lock = dir.recovery_lock_path().unwrap();
    let journal = dir.recovery_path().unwrap();
    fs::write(t.0.join(DIR).join("home.html"), "<h1>Home</h1>").unwrap();
    assert_eq!(read(&t.0, "home").unwrap(), "<h1>Home</h1>");
    assert_eq!(list(&t.0).unwrap().len(), 1);
    assert!(!lock.exists());
    assert!(!journal.exists());

    let private = checkout();
    let absent = private.0.join("design-txns");
    super::super::transaction::TEST_RECOVERY_DIR.with_borrow_mut(|dir| *dir = Some(absent.clone()));
    assert_eq!(read(&t.0, "home").unwrap(), "<h1>Home</h1>");
    super::super::transaction::TEST_RECOVERY_DIR.with_borrow_mut(|dir| *dir = None);
    assert!(!absent.exists());

    let reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)
        .unwrap();
    reader.try_lock_shared().unwrap();
    assert_eq!(read(&t.0, "home").unwrap(), "<h1>Home</h1>");
}


#[cfg(windows)]
#[test]
fn stale_cleanup_deletes_an_owned_file_by_handle() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let name = format!(".backup-{}", uuid::Uuid::new_v4().simple());
    let leftover = folder.join(name);
    fs::write(&leftover, "stale").unwrap();
    let now = std::time::SystemTime::now();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    assert_eq!(sweep_leftovers_at(&dir, now), 0);
    assert_eq!(sweep_leftovers_at(&dir, now + STALE_LEFTOVER_AGE * 2), 1);
    assert!(!leftover.exists());
}


#[test]
fn abandoned_delete_recovers_after_rename_and_uses_private_metadata() {
    let t = round9_delete_fixture();
    let moved = checkout();
    let root = moved.0.join("moved");
    let mut canvas = canvas_read(&t.0).unwrap();
    canvas.boards.remove("hero.html");
    let remaining: Vec<_> = comments(&t.0)
        .unwrap()
        .into_iter()
        .filter(|comment| comment.artboard != "hero.html")
        .collect();
    let updates = [
        ("canvas.json", encode_canvas(&canvas).unwrap()),
        (COMMENTS, check_comments(&remaining, &provenance::checkout_binding(&t.0)).unwrap()),
    ];
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        pending_delete(&dir, &updates)?;
        dir.write_atomic("canvas.json", updates[0].1.as_bytes())?;
        assert_eq!(
            sweep_leftovers_at(&dir, std::time::SystemTime::now() + STALE_LEFTOVER_AGE * 2),
            0
        );
        dir.recovery_path()
    })
    .unwrap();
    let old_token = checkout_token(&t.0).unwrap();
    fs::rename(&t.0, &root).unwrap();
    assert_ne!(checkout_token(&root).unwrap(), old_token);
    write(&root, "probe", "new").unwrap();
    assert!(!root.join(DIR).join("hero.html").exists());
    assert_eq!(
        fs::read(root.join(DIR).join("canvas.json")).unwrap(),
        updates[0].1.as_bytes()
    );
    assert_eq!(
        fs::read(root.join(DIR).join(COMMENTS)).unwrap(),
        updates[1].1.as_bytes()
    );
    assert!(!journal.exists());
}


#[test]
fn abandoned_delete_preserves_a_newer_board_with_the_same_filename() {
    let t = round9_delete_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let before = fs::read(t.0.join(DIR).join(COMMENTS)).unwrap();
    pending_delete(&dir, &[(COMMENTS, "[]".into())]).unwrap();
    dir.write_atomic("hero.html", b"<h1>Replacement</h1>")
        .unwrap();
    write(&t.0, "probe", "<p>New</p>").unwrap();
    assert_eq!(read(&t.0, "hero.html").unwrap(), "<h1>Replacement</h1>");
    assert_eq!(fs::read(t.0.join(DIR).join(COMMENTS)).unwrap(), before);
    assert!(!dir.recovery_path().unwrap().exists());
}


#[test]
fn abandoned_delete_rolls_back_planned_metadata_when_board_changes_externally() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    dir.write_atomic(
        "canvas.json",
        br#"{"boards":{"hero.html":{"x":1,"y":2,"group":"Landing","sessionId":"thread-owner-1"}}}"#,
    )
    .unwrap();
    let before_canvas = fs::read(folder.join("canvas.json")).unwrap();
    let before_comments = fs::read(folder.join(COMMENTS)).unwrap();

    let mut planned_canvas = canvas_read(&t.0).unwrap();
    planned_canvas.boards.remove("hero.html");
    let remaining_comments: Vec<_> = comments(&t.0)
        .unwrap()
        .into_iter()
        .filter(|comment| comment.artboard != "hero.html")
        .collect();
    let updates = [
        ("canvas.json", encode_canvas(&planned_canvas).unwrap()),
        (COMMENTS, check_comments(&remaining_comments, &provenance::checkout_binding(&t.0)).unwrap()),
    ];
    pending_delete(&dir, &updates).unwrap();
    // Simulate a crash after writing planned metadata, before deleting hero.html.
    for (name, planned) in &updates {
        dir.write_atomic(name, planned.as_bytes()).unwrap();
    }
    // External edit replaces hero.html before crash recovery runs.
    dir.write_atomic("hero.html", b"<h1>Edited externally</h1>")
        .unwrap();

    write(&t.0, "probe", "<p>New</p>").unwrap();

    assert_eq!(
        read(&t.0, "hero.html").unwrap(),
        "<h1>Edited externally</h1>"
    );
    assert_eq!(fs::read(folder.join("canvas.json")).unwrap(), before_canvas);
    assert_eq!(fs::read(folder.join(COMMENTS)).unwrap(), before_comments);
    let recovered_canvas = canvas_read(&t.0).unwrap();
    let hero_placement = recovered_canvas.boards.get("hero.html").unwrap();
    assert_eq!(hero_placement.x, 1.0);
    assert_eq!(hero_placement.y, 2.0);
    assert_eq!(hero_placement.group.as_deref(), Some("Landing"));
    assert_eq!(hero_placement.session_id.as_deref(), Some("thread-owner-1"));
    assert!(comments(&t.0)
        .unwrap()
        .iter()
        .any(|comment| comment.id == "hero-comment"));
    assert!(!dir.recovery_path().unwrap().exists());
}


#[test]
fn interrupted_delete_stays_on_its_originating_branch() {
    let t = round9_delete_fixture();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&t.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-b", "branch-a"]);
    git(&[
        "-c",
        "user.name=PandaCode",
        "-c",
        "user.email=design@example.test",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "--allow-empty",
        "-m",
        "Test",
    ]);
    git(&["branch", "branch-b"]);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    pending_delete(&dir, &[]).unwrap();
    let journal = dir.recovery_path().unwrap();

    // An external Git switch keeps the untracked artboard's bytes and inode.
    git(&["switch", "branch-b"]);
    system_save(&t.0, DesignTokens::default(), "Branch B rules").unwrap();
    assert!(t.0.join(DIR).join("hero.html").exists());
    assert!(journal.exists());

    git(&["switch", "branch-a"]);
    let switched = with_checkout_lock(&t.0, || {
        with_recovered_design(&t.0, || {
            assert!(!t.0.join(DIR).join("hero.html").exists());
            assert!(!journal.exists());
            crate::workspace::git_switch(&t.0, "branch-b", crate::workspace::Trust::Desktop)
        })
    })
    .unwrap();
    assert_eq!(switched.current, "branch-b");
}


#[cfg(unix)]
#[test]
fn worktree_merge_waits_for_design_and_recovers_its_originating_branch() {
    use crate::workspace::Trust;

    let main = round9_delete_fixture();
    let linked = checkout();
    let git = |root: &Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args([
                "-c",
                "user.name=PandaCode",
                "-c",
                "user.email=design@example.test",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&main.0, &["init", "-b", "main"]);
    git(&main.0, &["commit", "--allow-empty", "-m", "Base"]);
    git(
        &main.0,
        &[
            "worktree",
            "add",
            "-b",
            "feature",
            linked.0.to_str().unwrap(),
        ],
    );
    git(&linked.0, &["commit", "--allow-empty", "-m", "Feature"]);
    git(&main.0, &["switch", "-c", "originating"]);

    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&main.0).unwrap();
    let task = store
        .create_session(&project.id, "codex", "default", "ask")
        .unwrap();
    store
        .attach_worktree(&task.id, &linked.0, "feature")
        .unwrap();
    let store = Arc::new(Mutex::new(store));
    let expected = checkout_token(&main.0).unwrap();

    std::thread::scope(|scope| {
        let (merge, journal) = with_checkout_lock(&main.0, || {
            let merge =
                scope.spawn(|| crate::merge_task_worktree(&store, &task.id, Trust::Desktop));
            let pinned = in_checkout(&main.0, |checkout| {
                Ok(CHECKOUT_LOCKS.lock().unwrap()[&checkout.identity].clone())
            })?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while pinned.strong_count() < 2 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "merge did not wait for Design"
                );
                std::thread::yield_now();
            }
            assert_eq!(checkout_token(&main.0)?, expected);
            write_ui_checked_unlocked(
                &main.0,
                "draft.html",
                "<p>Created before merge</p>",
                None,
                Some(true),
                None,
                None,
                None,
            )?;
            let dir = design_dir(&main.0, false)?.unwrap();
            pending_delete(&dir, &[])?;
            Ok((merge, dir.recovery_path()?))
        })
        .unwrap();
        let merged = merge.join().unwrap().unwrap();
        assert_eq!(merged.switched_from.as_deref(), Some("originating"));
        assert_eq!(merged.target, "main");
        assert_eq!(merged.commits, 1);
        assert!(!journal.exists());
    });
    assert!(!main.0.join(DIR).join("hero.html").exists());
    assert_eq!(
        read(&main.0, "draft").unwrap(),
        "<p>Created before merge</p>"
    );
    assert_eq!(
        with_desktop_mutation_checkout(
            &store,
            &project.id,
            None,
            &main.0,
            Some(&expected),
            |_| -> Result<()> { panic!("a stale Design write reached the new branch") }
        )
        .unwrap_err(),
        CHECKOUT_CHANGED,
    );
}


#[test]
fn interrupted_delete_recovery_rolls_back_owned_siblings_of_an_external_edit() {
    for (changed, initially_absent) in [
        ("hero.html", false),
        ("canvas.json", false),
        ("canvas.json", true),
        (COMMENTS, false),
        (COMMENTS, true),
    ] {
        let t = round9_delete_fixture();
        let dir = design_dir(&t.0, false).unwrap().unwrap();
        let folder = t.0.join(DIR);
        let updates = [
            ("canvas.json", r#"{"boards":{}}"#.into()),
            (COMMENTS, "[]".into()),
        ];
        let original = round9_delete_bytes(&t);
        if initially_absent {
            fs::remove_file(folder.join(changed)).unwrap();
        }
        pending_delete(&dir, &updates).unwrap();
        for (name, planned) in &updates {
            if *name != changed {
                dir.write_atomic(name, planned.as_bytes()).unwrap();
            }
        }
        fs::write(folder.join(changed), b"external bytes").unwrap();
        write(&t.0, "probe", "<p/>").unwrap();
        for (name, before) in ["hero.html", "canvas.json", COMMENTS]
            .into_iter()
            .zip(original)
        {
            let expected = if name == changed {
                b"external bytes".as_slice()
            } else {
                &before
            };
            assert_eq!(fs::read(folder.join(name)).unwrap(), expected);
        }
        if changed == "hero.html" {
            assert!(canvas_read(&t.0).unwrap().boards.contains_key("hero.html"));
            assert!(comments(&t.0)
                .unwrap()
                .iter()
                .any(|pin| pin.artboard == "hero.html"));
        }
        assert!(!dir.recovery_path().unwrap().exists());
    }
}


#[test]
fn interrupted_delete_never_restores_pins_after_the_board_is_irrecoverable() {
    let t = round9_delete_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let folder = t.0.join(DIR);
    let updates = [
        ("canvas.json", r#"{"boards":{}}"#.into()),
        (COMMENTS, "[]".into()),
    ];
    pending_delete(&dir, &updates).unwrap();
    for (name, planned) in &updates {
        dir.write_atomic(name, planned.as_bytes()).unwrap();
    }
    // Simulate the crash window in the previous delete protocol.
    fs::remove_file(folder.join("hero.html")).unwrap();
    let external = br#"{"boards":{"home.html":{"x":120,"y":0}}}"#;
    fs::write(folder.join("canvas.json"), external).unwrap();

    write(&t.0, "hero.html", "<p>A new board</p>").unwrap();
    assert!(comments(&t.0).unwrap().is_empty());
    assert_eq!(fs::read(folder.join("canvas.json")).unwrap(), external);
    assert!(!dir.recovery_path().unwrap().exists());
}


#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn exclusive_publication_survives_interruption_with_one_link() {
    use std::os::unix::fs::MetadataExt;

    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_atomic_write_hook(
            Box::new(|name, published| {
                if name == "home.html" && published {
                    panic!("simulated crash immediately after publication");
                }
                Ok(())
            }),
            || dir.write_atomic("home.html", b"published"),
        )
    }));
    assert!(crash.is_err());
    assert_eq!(
        fs::metadata(t.0.join(DIR).join("home.html"))
            .unwrap()
            .nlink(),
        1
    );
    assert_eq!(read(&t.0, "home").unwrap(), "published");
}


#[cfg(unix)]
#[test]
fn exclusive_publication_preserves_an_editor_file_created_after_quarantine() {
    let t = checkout();
    write(&t.0, "home", "original").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let expected = dir.live_revision("home.html").unwrap();
    let live = t.0.join(DIR).join("home.html");
    let editor = live.clone();
    BEFORE_RECOVERY_PUBLICATION.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move |_| {
            fs::write(editor, "editor's change").unwrap()
        }));
    });
    let mut receipt = None;
    let error = dir
        .publish_artboard("home.html", b"planned", &expected, &mut receipt)
        .unwrap_err();
    assert!(error.message.starts_with(ARTBOARD_PUBLICATION_CONFLICT));
    assert!(!error.published);
    assert!(receipt.is_none());
    assert_eq!(fs::read_to_string(live).unwrap(), "editor's change");
}


#[cfg(unix)]
#[test]
fn exclusive_restoration_keeps_the_destination_and_then_moves_one_link() {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};

    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let folder = t.0.join(DIR);
    let source = folder.join("backup");
    let live = folder.join("home.html");
    fs::write(&source, "original").unwrap();
    fs::write(&live, "editor's change").unwrap();
    let fd = dir.fd.as_raw_fd();
    assert_eq!(
        rename_noreplace(fd, c"backup", fd, c"home.html")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert!(dir
        .restore_quarantined_board("backup", "home.html")
        .is_err());
    assert_eq!(fs::read_to_string(&live).unwrap(), "editor's change");
    assert_eq!(fs::metadata(&source).unwrap().nlink(), 1);

    fs::remove_file(&live).unwrap();
    dir.restore_quarantined_board("backup", "home.html")
        .unwrap();
    assert!(!source.exists());
    assert_eq!(fs::metadata(&live).unwrap().nlink(), 1);
    assert_eq!(fs::read_to_string(live).unwrap(), "original");
}


#[test]
fn delete_recovery_preserves_edits_after_classification() {
    for initially_present in [false, true] {
        let t = round9_delete_fixture();
        let dir = design_dir(&t.0, false).unwrap().unwrap();
        let path = t.0.join(DIR).join(COMMENTS);
        if !initially_present {
            fs::remove_file(&path).unwrap();
        }
        pending_delete(&dir, &[(COMMENTS, "[]".into())]).unwrap();
        let live = path.clone();
        AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(|hook| {
            *hook = Some(Box::new(move || {
                fs::write(live, b"external comments").unwrap()
            }));
        });

        let _ = dir.recover_transaction();
        assert_eq!(fs::read(&path).unwrap(), b"external comments");
        assert_eq!(
            fs::read(t.0.join(DIR).join("hero.html")).unwrap(),
            b"<h1>Hero</h1>"
        );
    }
}


#[test]
fn exact_snapshot_never_aliases_a_missing_listed_filename() {
    let t = checkout();
    write(&t.0, "home", "Surviving board").unwrap();
    assert_eq!(read_snapshot(&t.0, "Home").unwrap().name, "home.html");
    assert_eq!(read(&t.0, "Home").unwrap(), "Surviving board");
    assert!(read(&t.0, "Home.html").is_err());
    assert!(preview_snapshot(&t.0, "Home.html").is_err());
    assert_eq!(
        read_snapshot_matching(&t.0, "Home.html", true).unwrap_err(),
        "No artboard named Home.html."
    );
    assert_eq!(
        read_snapshot_matching(&t.0, "home.html", true)
            .unwrap()
            .html,
        "Surviving board"
    );
}


#[test]
fn queued_agent_write_rechecks_project_and_session_routes() {
    for relink in [true, false] {
        let original = checkout();
        let changed = checkout();
        let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&original.0).unwrap();
        let session = store
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
        let expected = checkout_token(&original.0).unwrap();
        let store = Mutex::new(store);
        std::thread::scope(|scope| {
            let writer = with_checkout_lock(&original.0, || {
                let guard = crate::task_mode_gate::write();
                let (ready, wait_for_writer) = std::sync::mpsc::channel();
                let (store, session_id, project_id, root, token) =
                    (&store, &session.id, &project.id, &original.0, &expected);
                let writer = scope.spawn(move || {
                    ready.send(()).unwrap();
                    with_agent_write_checkout(store, session_id, project_id, root, token, || {
                        panic!("stale agent route committed")
                    })
                });
                wait_for_writer.recv().unwrap();
                {
                    let store = store.lock().unwrap();
                    if relink {
                        store.relink_project(&project.id, &changed.0)?;
                    } else {
                        let other = store.add_project(&changed.0)?;
                        store
                            .db
                            .execute(
                                "UPDATE sessions SET project_id=?2 WHERE id=?1",
                                (&session.id, &other.id),
                            )
                            .map_err(|error| error.to_string())?;
                    }
                }
                drop(guard);
                Ok(writer)
            })
            .unwrap();
            let result: Result<()> = writer.join().unwrap();
            assert_eq!(result.unwrap_err(), CHECKOUT_CHANGED);
        });
        assert!(!original.0.join(DIR).join("unexpected.html").exists());
    }
}


#[test]
fn round_fix_tag_block_and_selectors_are_hidden_characters() {
    for c in [
        '\u{E0000}',
        '\u{E0001}',
        '\u{E0002}',
        '\u{E001F}',
        '\u{E0041}',
        '\u{E007F}',
    ] {
        assert!(has_disallowed_invisible(&format!("a{c}b"), true), "{c:?}");
    }
    for c in [
        '\u{FE00}',
        '\u{FE0F}',
        '\u{E0100}',
        '\u{E01EF}',
        '\u{200B}',
        '\u{202E}',
    ] {
        assert!(has_disallowed_invisible(&format!("a {c} b"), true), "{c:?}");
    }
    assert!(!has_disallowed_invisible("👩\u{200D}💻 a\nb\tc\r", true));
    assert!(has_disallowed_invisible("a\nb", false));

    let (cleaned, stripped) =
        strip_disallowed_invisible("Use\u{E0000} tokens\u{200B}\u{E0041}\u{E0100}.\nOk", true);
    assert_eq!(cleaned, "Use tokens.\nOk");
    assert!(stripped);
    assert_eq!(
        strip_disallowed_invisible("a\nb", true),
        ("a\nb".into(), false)
    );
    assert_eq!(
        strip_disallowed_invisible("a\nb", false),
        ("ab".into(), true)
    );
}
