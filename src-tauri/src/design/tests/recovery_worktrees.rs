//! Delete-transaction recovery, worktree pins and removal, audits, placement and agent patches.
use super::*;

#[test]
fn delete_transaction_recovery_restores_modified_quarantined_board_and_rolls_back_metadata() {
    let t = checkout();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "hero", "html": "<p>Hero</p>", "group": "Landing", "width": 420}),
    )
    .unwrap();
    let folder = t.0.join(DIR);
    let comment_bytes = r#"[{"id":"c1","artboard":"hero.html","selector":"p","bbox":{"x":0,"y":0,"width":10,"height":10},"text":"Fix spacing","status":"open","createdAt":"2026-01-01T00:00:00Z"}]"#;
    fs::write(folder.join(COMMENTS), comment_bytes).unwrap();
    let original_canvas = fs::read_to_string(folder.join("canvas.json")).unwrap();
    let original_comments = fs::read_to_string(folder.join(COMMENTS)).unwrap();

    let planned_canvas = "{\"boards\":{}}\n".to_owned();
    let planned_comments = "[]\n".to_owned();
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let revision = dir.stat_file("hero.html")?.unwrap().key.unwrap();
        dir.begin_delete_transaction(
            "hero.html",
            revision,
            &[
                ("canvas.json", planned_canvas.clone()),
                (COMMENTS, planned_comments.clone()),
            ],
        )?;
        dir.write_atomic("canvas.json", planned_canvas.as_bytes())?;
        dir.write_atomic(COMMENTS, planned_comments.as_bytes())?;
        dir.recovery_path()
    })
    .unwrap();

    let journal_json: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let quarantine = journal_json["delete"]["quarantine"].as_str().unwrap();
    // Move `hero.html` to its quarantine name and modify it externally so recovery sees
    // `(None, Some(false))`: live board absent, quarantined board present with changed identity.
    fs::rename(folder.join("hero.html"), folder.join(quarantine)).unwrap();
    fs::write(
        folder.join(quarantine),
        "<p>Externally modified hero content</p>",
    )
    .unwrap();
    assert!(!folder.join("hero.html").exists());
    assert!(folder.join(quarantine).exists());

    // Next write triggers `recover_transaction()`.
    write(&t.0, "probe", "<p>Probe</p>").unwrap();
    assert!(!journal.exists());
    assert!(!folder.join(quarantine).exists());
    assert_eq!(
        fs::read_to_string(folder.join("hero.html")).unwrap(),
        "<p>Externally modified hero content</p>"
    );
    assert_eq!(
        fs::read_to_string(folder.join("canvas.json")).unwrap(),
        original_canvas
    );
    assert_eq!(
        fs::read_to_string(folder.join(COMMENTS)).unwrap(),
        original_comments
    );
}


#[test]
fn delete_transaction_recovery_restores_stranded_quarantine_when_metadata_externally_mutated() {
    let t = checkout();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "hero", "html": "<p>Hero</p>", "group": "Landing", "width": 420}),
    )
    .unwrap();
    let folder = t.0.join(DIR);
    let planned_canvas = "{\"boards\":{}}\n".to_owned();
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let revision = dir.stat_file("hero.html")?.unwrap().key.unwrap();
        dir.begin_delete_transaction(
            "hero.html",
            revision,
            &[("canvas.json", planned_canvas.clone())],
        )?;
        dir.recovery_path()
    })
    .unwrap();

    let journal_json: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let quarantine = journal_json["delete"]["quarantine"].as_str().unwrap();
    fs::rename(folder.join("hero.html"), folder.join(quarantine)).unwrap();
    // Mutate `canvas.json` into a third state so `matching_targets` returns `None`.
    let external_canvas = "{\"boards\":{\"external.html\":{\"x\":120,\"y\":0}}}\n";
    fs::write(folder.join("canvas.json"), external_canvas).unwrap();
    assert!(!folder.join("hero.html").exists());
    assert!(folder.join(quarantine).exists());

    // Next write triggers `recover_transaction()` -> `restore_stranded_quarantines()`.
    write(&t.0, "probe", "<p>Probe</p>").unwrap();
    assert!(!journal.exists());
    assert!(!folder.join(quarantine).exists());
    assert_eq!(
        fs::read_to_string(folder.join("hero.html")).unwrap(),
        "<p>Hero</p>"
    );
    assert_eq!(
        fs::read_to_string(folder.join("canvas.json")).unwrap(),
        external_canvas
    );
}


#[test]
fn screenshot_width_arg_saturates_values_above_u32_max() {
    assert_eq!(screenshot_width_arg(&json!({})), None);
    assert_eq!(screenshot_width_arg(&json!({"width": 390})), Some(390));
    // 2^32 + 390 must saturate to u32::MAX (clamping to 3840) rather than wrapping to 390.
    let overflow = screenshot_width_arg(&json!({"width": 4_294_967_686u64}));
    assert_eq!(overflow, Some(u32::MAX));
    assert_eq!(screenshot::artboard_width("", overflow).unwrap(), 3840);
    assert_eq!(
        screenshot_width_arg(&json!({"width": u64::MAX})),
        Some(u32::MAX)
    );
}


#[test]
fn design_audit_defaults_to_exact_matching_and_supports_case_insensitive_opt_out() {
    let t = checkout();
    write(&t.0, "home", "<main style=\"color:#123456\">Home</main>").unwrap();

    // Default (`exact = None`) and explicit `exact = Some(true)` require the stored spelling.
    for exact in [None, Some(true)] {
        let err = with_checkout_lock(&t.0, || design_audit_unlocked(&t.0, "Home.html", exact))
            .unwrap_err();
        assert_eq!(err, "No artboard named Home.html.");
        let err =
            with_checkout_lock(&t.0, || design_audit_unlocked(&t.0, "Home", exact)).unwrap_err();
        assert_eq!(err, "No artboard named Home.html.");

        let report =
            with_checkout_lock(&t.0, || design_audit_unlocked(&t.0, "home.html", exact)).unwrap();
        assert_eq!(report.artboard, "home.html");
        assert_eq!(report.hardcoded_colors, ["#123456"]);
    }

    // Opting out with `exact = Some(false)` resolves case variants to the stored spelling.
    for requested in ["Home.html", "HOME", "hOmE.html"] {
        let report =
            with_checkout_lock(&t.0, || design_audit_unlocked(&t.0, requested, Some(false)))
                .unwrap();
        assert_eq!(report.artboard, "home.html");
        assert_eq!(report.hardcoded_colors, ["#123456"]);
    }
}


#[cfg(unix)]
#[test]
fn metadata_publication_preserves_edits_after_the_read() {
    for name in [
        "canvas.json",
        "tokens.json",
        "tokens.css",
        "system.md",
        COMMENTS,
    ] {
        let t = checkout();
        let dir = design_dir_for_write(&t.0, true).unwrap().unwrap();
        let path = t.0.join(DIR).join(name);
        fs::write(&path, "Original").unwrap();
        assert_eq!(
            dir.read_bounded(name, MAX_SYSTEM).unwrap().as_deref(),
            Some("Original")
        );
        fs::write(&path, "External edit made after the read").unwrap();
        assert!(dir.write_atomic(name, b"Planned").is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "External edit made after the read"
        );

        drop(dir);
        let dir = design_dir_for_write(&t.0, true).unwrap().unwrap();
        let edited = path.clone();
        let err = with_atomic_write_hook(
            Box::new(move |target, published| {
                if target == name && !published {
                    fs::write(&edited, "External edit made during publication").unwrap();
                }
                Ok(())
            }),
            || dir.write_atomic(name, b"Planned"),
        )
        .unwrap_err();
        assert!(err.contains("changed"), "{err}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "External edit made during publication"
        );
    }
}


#[test]
fn archived_and_plan_tasks_cannot_admit_agent_design_writes() {
    let t = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&t.0).unwrap();
    let archived = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let plan = store
        .create_session(&project.id, "codex", "m", "plan")
        .unwrap();
    store
        .update(&archived.id, None, Some(true), None, None, None)
        .unwrap();
    for (task, error) in [
        (
            archived,
            "This thread is archived. Restore it to edit designs.",
        ),
        (plan, "This host action is unavailable in Plan mode"),
    ] {
        assert_eq!(task_root_from(&store, &task.id, true).unwrap_err(), error);
        assert!(task_root_from(&store, &task.id, false).is_ok());
    }
}


#[test]
fn switch_branch_rejects_task_attached_while_waiting_for_checkout() {
    let root = checkout();
    let linked = checkout();
    register_test_worktree(&root.0, &linked.0);
    let store = Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap());
    let (project, task, stored) = {
        let db = store.lock().unwrap();
        let project = db.add_project(&root.0).unwrap();
        let task = db.create_session(&project.id, "codex", "m", "ask").unwrap();
        let stored = StoredCheckout::from_store(&db, &project.id, Some(&task.id)).unwrap();
        (project, task, stored)
    };
    let key = checkout_key(&open_checkout_dir(&root.0).unwrap());
    std::thread::scope(|scope| {
        let worker = with_checkout_lock(&root.0, || {
            let worker = scope.spawn(|| {
                crate::switch_branch_in_checkout(
                    &store,
                    &project.id,
                    Some(&task.id),
                    &stored,
                    |_| -> Result<()> { panic!("Git ran in the former checkout") },
                )
            });
            wait_for_checkout_waiter(&key);
            let _mode_gate = crate::task_mode_gate::write();
            store
                .lock()
                .unwrap()
                .attach_canonical_worktree(&task.id, &linked.0, "test")?;
            Ok(worker)
        })
        .unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err(), CHECKOUT_CHANGED);
    });
}


#[test]
fn worktree_removal_holds_the_os_lock_after_releasing_directory_pins() {
    let recovery = checkout();
    let _recovery = RecoveryOverride::dir(&recovery.0.join("txns"));
    let t = checkout();
    let main = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let path = dir.recovery_lock_path().unwrap();
    drop(dir);
    let competing_handle = || {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap()
    };
    with_checkout_removal_lock(
        &main.0,
        &t.0,
        |present| {
            assert!(present);
            assert!(matches!(
                competing_handle().try_lock(),
                Err(fs::TryLockError::WouldBlock)
            ));
            Ok(())
        },
        |present, ()| {
            assert!(present);
            fs::remove_dir_all(&t.0).unwrap();
            assert!(matches!(
                competing_handle().try_lock(),
                Err(fs::TryLockError::WouldBlock)
            ));
            Ok(())
        },
    )
    .unwrap();
    assert!(competing_handle().try_lock().is_ok());
}


#[test]
fn design_reader_rejects_a_snapshot_that_raced_first_lock_creation() {
    let recovery = checkout();
    let _recovery = RecoveryOverride::dir(&recovery.0.join("txns"));
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let path = dir.recovery_lock_path().unwrap();
    assert!(!path.exists());
    fs::write(t.0.join(DIR).join("home.html"), "<h1>Home</h1>").unwrap();
    let result = with_checkout_lock(&t.0, || {
        let snapshot = list_unlocked(&t.0)?;
        let _other = dir.lock_recovery_state()?;
        Ok(snapshot)
    });
    assert!(result.unwrap_err().contains("busy in another process"));
    assert_eq!(list(&t.0).unwrap().len(), 1);
}


#[cfg(windows)]
#[test]
fn windows_metadata_revision_detects_an_edit_that_restores_the_write_time() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let path = t.0.join(DIR).join("home.html");
    fs::write(&path, vec![b'a'; MAX_ARTBOARD as usize + 1]).unwrap();
    let original = dir.stat_entry("home.html").unwrap().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut file = fs::File::options().write(true).open(&path).unwrap();
    use std::io::Write;
    file.write_all(b"b").unwrap();
    file.set_modified(original.modified).unwrap();
    drop(file);
    let current = dir.stat_entry("home.html").unwrap().unwrap();
    assert_eq!(original.len(), current.len());
    assert_eq!(original.modified, current.modified);
    assert_ne!(original.revision(), current.revision());
}


#[test]
fn worktree_registration_is_rechecked_before_serving_design_after_a_folder_swap() {
    let main = checkout();
    let root = main.0.join("worktree");
    fs::create_dir(&root).unwrap();
    register_test_worktree(&main.0, &root);
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&main.0).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let task = store
        .create_worktree_session_on(&task, &root, None)
        .unwrap();
    let stored = StoredCheckout::from_store(&store, &project.id, Some(&task.id)).unwrap();
    assert!(stored.with_resolved(list).unwrap().is_empty());
    assert!(stored
        .with_resolved(|path| {
            fs::rename(path, main.0.join("previous")).unwrap();
            fs::create_dir(path).unwrap();
            list(path)
        })
        .is_err());
    assert!(stored.resolve().is_err());
}


#[test]
fn first_design_mutation_holds_the_os_checkout_lock_before_editing() {
    let recovery = checkout();
    let _recovery = RecoveryOverride::dir(&recovery.0.join("txns"));
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let lock_path = dir.recovery_lock_path().unwrap();
    assert!(!lock_path.exists());
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&t.0).unwrap();
    let expected = checkout_token(&t.0).unwrap();
    with_desktop_mutation_checkout(
        &Mutex::new(store),
        &project.id,
        None,
        &t.0,
        Some(&expected),
        |_| {
            let competing = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(lock_path)
                .unwrap();
            assert!(matches!(
                competing.try_lock(),
                Err(fs::TryLockError::WouldBlock)
            ));
            Ok(())
        },
    )
    .unwrap();
}


#[test]
fn project_checkout_rejects_network_and_device_path_prefixes() {
    for path in [
        "//example.invalid/share/checkout",
        r"\\example.invalid\share\checkout",
        r"\\?\UNC\example.invalid\share\checkout",
        r"\\.\C:\checkout",
    ] {
        assert!(validate_checkout_path(Path::new(path)).is_err(), "{path}");
        assert!(open_checkout_dir(Path::new(path)).is_err(), "{path}");
    }
}


#[test]
fn delete_recovery_losing_quarantined_board_before_rollback_finishes_owned_metadata() {
    let t = round9_delete_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let folder = t.0.join(DIR);
    let updates = [
        ("canvas.json", r#"{"boards":{}}"#.into()),
        (COMMENTS, "[]".into()),
    ];
    pending_delete(&dir, &updates).unwrap();
    dir.write_atomic(COMMENTS, b"[]").unwrap();
    let journal = dir.recovery_path().unwrap();
    let value: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let backup = folder.join(value["delete"]["quarantine"].as_str().unwrap());
    fs::rename(folder.join("hero.html"), &backup).unwrap();
    let external = br#"{"boards":{"external.html":{"x":120,"y":0}}}"#;
    fs::write(folder.join("canvas.json"), external).unwrap();
    AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || fs::remove_file(backup).unwrap()));
    });
    dir.recover_transaction().unwrap();
    assert_eq!(fs::read(folder.join(COMMENTS)).unwrap(), b"[]");
    assert_eq!(fs::read(folder.join("canvas.json")).unwrap(), external);
    assert!(!journal.exists());
}


#[cfg(unix)]
#[test]
fn worktree_destination_binding_rejects_swapped_parent_before_exec() {
    let t = checkout();
    fs::create_dir(t.0.join("container")).unwrap();
    let parent = open_checkout_dir(&t.0.join("container")).unwrap();
    let child = parent.create_child(std::ffi::OsStr::new("new")).unwrap();
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", "touch should-not-exist"]);
    parent.bind_child_validation(&child, &mut command).unwrap();
    fs::rename(t.0.join("container"), t.0.join("moved")).unwrap();
    fs::create_dir_all(t.0.join("container/new")).unwrap();
    assert!(command.status().is_err());
    assert!(!t.0.join("container/new/should-not-exist").exists());
    assert!(!t.0.join("moved/new/should-not-exist").exists());
}


#[cfg(unix)]
#[test]
fn worktree_removal_rejects_swapped_target_and_parent_without_deleting() {
    for swap_parent in [false, true] {
        let t = checkout();
        fs::create_dir_all(t.0.join("container/target")).unwrap();
        let parent = open_checkout_dir(&t.0.join("container")).unwrap();
        let target = parent.open_child(std::ffi::OsStr::new("target")).unwrap();
        fs::write(t.0.join("container/target/original"), b"keep").unwrap();
        let route = if swap_parent {
            t.0.join("container")
        } else {
            t.0.join("container/target")
        };
        fs::rename(&route, t.0.join("moved")).unwrap();
        fs::create_dir_all(t.0.join("container/target")).unwrap();
        fs::write(t.0.join("container/target/substitute"), b"keep").unwrap();
        assert!(parent.remove_child_tree(&target).is_err());
        assert!(t.0.join("container/target/substitute").exists());
        assert!(t
            .0
            .join(if swap_parent {
                "moved/target/original"
            } else {
                "moved/original"
            })
            .exists());
    }
}


#[test]
fn worktree_removal_holds_pins_while_deleting_children() {
    let recovery = checkout();
    let _recovery = RecoveryOverride::dir(&recovery.0.join("txns"));
    let main = checkout();
    let parent = checkout();
    let target = parent.0.join("target");
    fs::create_dir_all(target.join("nested/deep")).unwrap();
    fs::write(target.join("nested/deep/file"), b"remove").unwrap();
    #[cfg(unix)]
    {
        fs::write(main.0.join("outside"), b"keep").unwrap();
        std::os::unix::fs::symlink(&main.0, target.join("escape")).unwrap();
    }
    with_checkout_removal_lock(
        &main.0,
        &target,
        |_| Ok(()),
        |present, _| {
            assert!(present);
            let parent = open_checkout_dir(&parent.0)?;
            in_checkout(&target, |checkout| parent.remove_child_tree(checkout))
        },
    )
    .unwrap();
    assert!(!target.exists());
    #[cfg(unix)]
    assert_eq!(fs::read(main.0.join("outside")).unwrap(), b"keep");
}


#[test]
fn delete_recovery_losing_a_modified_quarantine_completes_irreversible_deletion() {
    let t = round9_delete_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let folder = t.0.join(DIR);
    pending_delete(&dir, &[(COMMENTS, "[]".into())]).unwrap();
    dir.write_atomic(COMMENTS, b"[]").unwrap();
    let journal = dir.recovery_path().unwrap();
    let value: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let backup = folder.join(value["delete"]["quarantine"].as_str().unwrap());
    fs::rename(folder.join("hero.html"), &backup).unwrap();
    fs::write(&backup, b"<p>External edit</p>").unwrap();
    AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || fs::remove_file(backup).unwrap()));
    });
    dir.recover_transaction().unwrap();
    assert_eq!(fs::read(folder.join(COMMENTS)).unwrap(), b"[]");
    assert!(!journal.exists());
}


#[test]
fn next_row_slot_follows_the_lowest_row_and_its_widths() {
    let extent = |left: f64, right: f64, top: f64, height: f64| Extent {
        left,
        right,
        top,
        height,
    };
    assert_eq!(next_row_slot(&[]), (0.0, 0.0));
    let narrow = [
        extent(0.0, 390.0, 0.0, 844.0),
        extent(490.0, 1770.0, 0.0, 844.0),
    ];
    assert_eq!(next_row_slot(&narrow), (1770.0 + PLACEMENT_GAP, 0.0));
    // A full row wraps below its tallest board, whatever order the boards come in.
    let heights = [500.0, 1284.0, 700.0, 300.0];
    let full: Vec<_> = (0..4)
        .map(|i| {
            let left = f64::from(i) * 1380.0;
            extent(left, left + 1280.0, 0.0, heights[i as usize])
        })
        .collect();
    let below = 1284.0 + PLACEMENT_GAP;
    assert_eq!(next_row_slot(&full), (0.0, below));
    let mut second = full.clone();
    second.push(extent(0.0, 1280.0, below, 400.0));
    assert_eq!(next_row_slot(&second), (1280.0 + PLACEMENT_GAP, below));
}


#[test]
fn short_declared_boards_wrap_into_a_tight_row() {
    let t = checkout();
    let heights = [400, 900, 600, 300];
    for (i, height) in heights.iter().enumerate() {
        let html = format!(r#"<meta name="artboard-height" content="{height}"><main>Board</main>"#);
        let args = json!({"name": format!("s{i}"), "html": html});
        tool(&t.0, "pandacode_design_write", &args).unwrap();
    }
    let args = json!({"name": "s4", "html": "<main>Undeclared</main>"});
    tool(&t.0, "pandacode_design_write", &args).unwrap();
    // The second row starts below the tallest declared board (900 px + header).
    let below = 900.0 + BOARD_HEADER + PLACEMENT_GAP;
    assert_eq!(placed_at(&t.0, "s4.html"), (0.0, below));
    for i in 0..4 {
        assert_eq!(placed_at(&t.0, &format!("s{i}.html")).1, 0.0, "s{i}");
    }
}


#[test]
fn agent_overwrites_and_patches_need_the_current_revision() {
    let t = checkout();
    let as_thread = |name: &str, args: Value| tool_for_session(&t.0, name, &args, Some("thread-a"));
    as_thread(
        "pandacode_design_write",
        json!({"name": "home", "html": "<main>Agent</main>"}),
    )
    .unwrap();
    // The user edits the thread's own board in the Studio.
    let edited = write(&t.0, "home", "<main>User edit</main>").unwrap();
    let refusal = blind_overwrite_error("home.html", edited.modified);
    assert!(refusal.contains(&edited.modified.to_string()), "{refusal}");
    let blind = as_thread(
        "pandacode_design_write",
        json!({"name": "home", "html": "<main>Blind</main>"}),
    );
    assert_eq!(blind.unwrap_err(), refusal);
    let patch = json!({"name": "Home", "operations": [{"action": "append_css", "value": "main{color:red}"}]});
    assert_eq!(
        as_thread("pandacode_design_patch", patch.clone()).unwrap_err(),
        refusal
    );
    assert_eq!(read(&t.0, "home").unwrap(), "<main>User edit</main>");
    // With the revision the refusal names, both proceed.
    let mut args = json!({"name": "home", "operations": patch["operations"]});
    args["expected_modified"] = json!(edited.modified);
    let patched = as_thread("pandacode_design_patch", args).unwrap();
    let revision = patched["saved"]["modified"].as_u64().unwrap();
    let args = json!({"name": "home", "html": "<main>Next</main>", "expected_modified": revision});
    as_thread("pandacode_design_write", args).unwrap();
    assert_eq!(read(&t.0, "home").unwrap(), "<main>Next</main>");
    // A new board still needs none.
    as_thread(
        "pandacode_design_write",
        json!({"name": "about", "html": "<main>About</main>"}),
    )
    .unwrap();
}


#[test]
fn width_arguments_outside_the_board_range_are_rejected() {
    let refused = "width must be between 200 and 3840.";
    for width in [0, 199, 3841] {
        let screenshot = json!({"name": "home", "width": width});
        assert_eq!(
            validate("pandacode_design_screenshot", &screenshot).unwrap_err(),
            refused
        );
        let write = json!({"name": "home", "html": "<p/>", "width": width});
        assert_eq!(
            validate("pandacode_design_write", &write).unwrap_err(),
            refused
        );
    }
    // Past u32 the integer check names the field instead of truncating it.
    let huge = json!({"name": "home", "html": "<p/>", "width": 4_294_967_496u64});
    assert_eq!(
        validate("pandacode_design_write", &huge).unwrap_err(),
        "Invalid argument: width"
    );
    for width in [200, 1280, 3840] {
        validate(
            "pandacode_design_screenshot",
            &json!({"name": "home", "width": width}),
        )
        .unwrap();
        let write = json!({"name": "home", "html": "<p/>", "width": width});
        validate("pandacode_design_write", &write).unwrap();
    }
}


/// The shared hidden-text cases of tests/fixtures/design-sanitizer-corpus.json, which
/// Studio and the benchmark assert too (tests/design-sanitizer-parity.test.mjs).
#[test]
fn hidden_text_rule_meets_the_shared_corpus() {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/design-sanitizer-corpus.json"
    ))
    .unwrap();
    let cases = corpus["hiddenText"].as_array().unwrap();
    assert!(cases.len() >= 20);
    for case in cases {
        let value = case["value"].as_str().unwrap();
        let hidden = case["hidden"].as_bool().unwrap();
        let multiline = case["hiddenMultiline"].as_bool().unwrap_or(hidden);
        assert_eq!(has_disallowed_invisible(value, false), hidden, "{}", case["id"]);
        assert_eq!(has_disallowed_invisible(value, true), multiline, "{}", case["id"]);
    }
}


#[test]
fn agent_patches_reach_the_board_size_cap() {
    let t = checkout();
    // A Studio-saved board past the agent write cap can still be patched.
    let big = format!("<p>Hello</p>{}", "x".repeat(200 * 1024));
    write_ui(&t.0, "big", &big, None).unwrap();
    tool_current(
        &t.0,
        "pandacode_design_patch",
        &json!({"name":"big","operations":[{"action":"replace","find":"Hello","value":"World"}]}),
    )
    .unwrap();
    assert!(read(&t.0, "big").unwrap().starts_with("<p>World</p>"));
    let ops = serde_json::from_value(
        json!([{"action":"replace","find":"a","value":"x".repeat(MAX_PATCHED_ARTBOARD)}]),
    )
    .unwrap();
    assert_eq!(patch_html("<p>a</p>", ops).unwrap_err(), PATCH_TOO_LARGE);
}
