//! Canvas placements: full saves, deltas, and repacks.
use super::*;

#[test]
fn canvas_delta_revisions_guard_external_swaps_and_chain_saves() {
    let t = checkout();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let update =
        |x| serde_json::from_value::<PlacementUpdates>(json!({"home.html": {"x": x}})).unwrap();
    let save = |x, revision| {
        with_checkout_lock(&t.0, || {
            canvas_save_delta_unlocked(&t.0, &update(x), revision)
        })
    };
    let first = save(10.0, canvas_read(&t.0).unwrap().modified).unwrap();
    let second = save(20.0, Some(first.modified)).unwrap();
    assert_ne!(first.modified, second.modified);
    assert_eq!(canvas_read(&t.0).unwrap().modified, Some(second.modified));
    assert_eq!(canvas_read(&t.0).unwrap().boards["home.html"].x, 20.0);
    let folder = t.0.join(DIR);
    let path = folder.join("canvas.json");
    let temporary = folder.join("external.json");
    let external = br#"{"boards":{"home.html":{"x":30,"y":50}}}"#;
    fs::write(&temporary, external).unwrap();
    fs::remove_file(&path).unwrap();
    fs::rename(&temporary, &path).unwrap();
    assert!(save(40.0, Some(second.modified))
        .unwrap_err()
        .contains("Canvas changed since you last read it"));
    assert_eq!(fs::read(path).unwrap(), external);
}

#[cfg(unix)]
#[test]
fn round22_desktop_rejects_a_replaced_checkout_parent() {
    let base = checkout();
    let parent = base.0.join("parent");
    let root = parent.join("checkout");
    fs::create_dir_all(&root).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let state = AppState {
        store: Arc::new(Mutex::new(store)),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let stored = design_root(&state, &project.id, None).unwrap();
    assert!(list(&stored).is_ok());

    let moved = base.0.join("moved");
    fs::rename(&parent, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &parent).unwrap();
    assert!(design_root(&state, &project.id, None).is_err());
    assert!(list(&stored).is_err());
    assert!(verify_expected_checkout(&moved.join("checkout"), stored.to_str()).is_err());
}

#[test]
fn round22_damaged_boards_allow_placement_and_deletion() {
    for contents in [vec![b'x'; 600 * 1024], vec![0xff]] {
        let t = checkout();
        write(&t.0, "damaged", "").unwrap();
        let mut pin = comment("damaged-pin");
        pin.artboard = "damaged.html".into();
        save_comments(&t.0, &[pin]).unwrap();
        let updates = serde_json::from_value(json!({"damaged.html": {"x": 0, "y": 0}})).unwrap();
        canvas_save_delta(&t.0, &updates).unwrap();
        let path = t.0.join(DIR).join("damaged.html");
        fs::write(&path, contents).unwrap();

        write_ui_checked(&t.0, "healthy", "", None, Some(true), Some(true), None).unwrap();
        write_ui_checked(
            &t.0,
            "duplicate",
            "",
            None,
            Some(true),
            None,
            Some("healthy.html"),
        )
        .unwrap();
        let canvas = canvas_read(&t.0).unwrap();
        assert_eq!(canvas.boards["healthy.html"].x, 1380.0);
        assert!(canvas.boards["duplicate.html"].x > canvas.boards["healthy.html"].x);

        delete(&t.0, "damaged.html").unwrap();
        assert!(!path.exists());
        assert!(!canvas_read(&t.0)
            .unwrap()
            .boards
            .contains_key("damaged.html"));
        assert!(comments(&t.0).unwrap().is_empty());
    }
}

#[test]
fn round22_placement_undo_checks_expected_fields() {
    let t = checkout();
    write(&t.0, "phone", "").unwrap();
    let save = |patch| {
        let updates = serde_json::from_value(json!({"phone.html": patch})).unwrap();
        canvas_save_delta(&t.0, &updates)
    };
    save(json!({"width": 390})).unwrap();
    let path = t.0.join(DIR).join("canvas.json");
    let before = fs::read(&path).unwrap();
    assert_eq!(
        save(json!({"width": 1280, "expected": {"width": 768}})).unwrap_err(),
        "Canvas placement conflict: this field changed since the edit."
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["phone.html"].width,
        Some(390.0)
    );
    save(json!({"width": 1280, "expected": {"width": 390, "group": null}})).unwrap();
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["phone.html"].width,
        Some(1280.0)
    );
}

#[test]
fn desktop_pin_rejects_edited_boards_and_canvas() {
    let t = checkout();
    let board = write(&t.0, "home", "<p>Before</p>").unwrap();
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    let pin = |board, canvas| {
        let mutation = serde_json::from_value(json!({
            "kind": "add",
            "comment": comment("anchored"),
            "expectedBoardModified": board,
            "expectedCanvasModified": canvas,
        }))
        .unwrap();
        with_checkout_lock(&t.0, || {
            save_comments_response_unlocked(&t.0, &[], Some(mutation), None)
        })
    };

    let updated = write(&t.0, "home", "<p>After</p>").unwrap();
    assert!(pin(board.modified, revision)
        .unwrap_err()
        .starts_with("Artboard changed"));
    let path = t.0.join(DIR).join("canvas.json");
    fs::write(&path, r#"{"boards":{"home.html":{"x":20,"y":10}}}"#).unwrap();
    assert!(pin(updated.modified, revision)
        .unwrap_err()
        .starts_with("Canvas changed"));
    let current = canvas_read(&t.0).unwrap().modified.unwrap();
    fs::write(t.0.join(DIR).join("home.html"), [0xff]).unwrap();
    assert!(pin(updated.modified, current)
        .unwrap_err()
        .starts_with("Artboard changed"));
    assert!(comments(&t.0).unwrap().is_empty());

    let fixed = write(&t.0, "home", "<p>Fixed</p>").unwrap();
    pin(fixed.modified, current).unwrap();
    assert_eq!(comments(&t.0).unwrap()[0].id, "anchored");
}

#[test]
fn creating_a_placed_board_preserves_inferred_positions() {
    let root = checkout();
    write(&root.0, "settings.html", "settings").unwrap();
    write(&root.0, "home.html", "home").unwrap();
    write_ui_checked(
        &root.0,
        "untitled.html",
        "new",
        None,
        Some(true),
        Some(true),
        None,
    )
    .unwrap();
    let canvas = canvas_read(&root.0).unwrap();
    assert_eq!(canvas.boards["home.html"].x, 0.0);
    assert_eq!(canvas.boards["settings.html"].x, 1380.0);
    assert_eq!(canvas.boards["untitled.html"].x, 2760.0);
}

#[cfg(unix)]
#[test]
fn design_desktop_root_rejects_replaced_stored_checkout_paths() {
    let root = checkout();
    let outside = checkout();
    let project_path = root.0.join("project");
    let worktree_path = root.0.join("worktree");
    fs::create_dir(&project_path).unwrap();
    fs::create_dir(&worktree_path).unwrap();
    register_test_worktree(&project_path, &worktree_path);
    register_test_worktree(&project_path, &outside.0);
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&project_path).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let worktree = store
        .create_worktree_session_on(&task, &worktree_path, None)
        .unwrap();
    let state = AppState {
        store: std::sync::Arc::new(Mutex::new(store)),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };

    write(&outside.0, "secret", "outside checkout").unwrap();
    for (path, session_id) in [
        (project_path, None),
        (worktree_path, Some(worktree.id.as_str())),
    ] {
        assert!(list(&design_root(&state, &project.id, session_id).unwrap())
            .unwrap()
            .is_empty());
        fs::rename(&path, path.with_extension("original")).unwrap();
        std::os::unix::fs::symlink(&outside.0, &path).unwrap();
        assert!(design_root(&state, &project.id, session_id).is_err());
        assert!(list(&path).is_err());
        assert!(verify_expected_checkout(&outside.0, path.to_str()).is_err());
        fs::remove_file(&path).unwrap();
        fs::rename(path.with_extension("original"), &path).unwrap();
    }
}

#[test]
fn round20_studio_duplicate_allocations_see_prior_persisted_placements() {
    let t = checkout();
    let html = r#"<meta name="artboard-width" content="400">"#;
    let write_at = |name, x| {
        write(&t.0, name, html).unwrap();
        let updates = serde_json::from_value(json!({
            (name): {"defaultX": x, "defaultY": 240, "width": 400}
        }))
        .unwrap();
        canvas_save_delta(&t.0, &updates).unwrap();
    };
    write_at("home.html", 0);
    write_at("phone.html", 500);
    // The two requested starting positions converge on the same slot.
    // The second write must see the first write's committed placement.
    let first = write_ui_checked(
        &t.0,
        "home-copy.html",
        html,
        None,
        Some(true),
        None,
        Some("home.html"),
    )
    .unwrap()
    .placement
    .unwrap();
    let second = write_ui_checked(
        &t.0,
        "phone-copy.html",
        html,
        None,
        Some(true),
        None,
        Some("phone.html"),
    )
    .unwrap()
    .placement
    .unwrap();
    assert_eq!((first.x, first.y), (1000.0, 240.0));
    assert_eq!((second.x, second.y), (1500.0, 240.0));
    let canvas = canvas_read(&t.0).unwrap();
    for (name, placement) in [("home-copy.html", first), ("phone-copy.html", second)] {
        assert_eq!(canvas.boards[name].x, placement.x);
        assert_eq!(canvas.boards[name].y, placement.y);
    }
}

#[test]
fn agent_board_write_preserves_placements_when_the_studio_adds_a_board() {
    let t = checkout();
    let html = r#"<meta name="artboard-width" content="400">"#;
    write(&t.0, "home.html", html).unwrap();
    write(&t.0, "settings.html", html).unwrap();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "about.html", "html": html}),
    )
    .unwrap();

    let before = canvas_read(&t.0).unwrap().boards;
    for (name, x) in [
        ("home.html", 0.0),
        ("settings.html", 500.0),
        ("about.html", 1000.0),
    ] {
        assert_eq!(
            before.get(name).map(|board| (board.x, board.y)),
            Some((x, 0.0)),
            "{name}"
        );
    }

    write_ui_checked(
        &t.0,
        "untitled.html",
        html,
        None,
        Some(true),
        Some(true),
        None,
    )
    .unwrap();
    let after = canvas_read(&t.0).unwrap().boards;
    for (name, board) in before {
        assert_eq!(
            (after[&name].x, after[&name].y),
            (board.x, board.y),
            "{name}"
        );
    }
    assert_eq!(
        (after["untitled.html"].x, after["untitled.html"].y),
        (1500.0, 0.0)
    );
}

#[test]
fn full_canvas_saves_reject_missing_or_stale_revisions_and_deleted_boards() {
    let t = checkout();
    write(&t.0, "home.html", "").unwrap();
    let move_board = |x| {
        let updates = serde_json::from_value(json!({"home.html":{"x":x}})).unwrap();
        canvas_save_delta(&t.0, &updates).unwrap();
    };
    move_board(1);
    let snapshot = canvas_read(&t.0).unwrap();
    let wire = serde_json::to_value(snapshot).unwrap();
    assert!(wire["modified"].is_u64());
    let snapshot: CanvasState = serde_json::from_value(wire).unwrap();
    with_checkout_lock(&t.0, || {
        canvas_save_checked(&t.0, &snapshot, snapshot.modified)
    })
    .unwrap();
    let stored: Value =
        serde_json::from_slice(&fs::read(t.0.join(DIR).join("canvas.json")).unwrap()).unwrap();
    assert!(stored.get("modified").is_none());
    let stale = canvas_read(&t.0).unwrap();
    let revision = stale.modified.unwrap();
    let replace =
        |expected| with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &stale, expected));
    assert!(replace(None)
        .unwrap_err()
        .contains("Canvas changed since you last read it"));
    move_board(2);
    assert!(replace(Some(revision))
        .unwrap_err()
        .contains("Canvas changed since you last read it"));
    assert_eq!(canvas_read(&t.0).unwrap().boards["home.html"].x, 2.0);

    let revision = canvas_revision(&t.0).unwrap();
    let before_delete = canvas_read(&t.0).unwrap();
    delete(&t.0, "home.html").unwrap();
    let replace_deleted = |expected| {
        with_checkout_lock(&t.0, || {
            canvas_save_checked(&t.0, &before_delete, Some(expected))
        })
    };
    assert!(replace_deleted(revision)
        .unwrap_err()
        .contains("Canvas changed since you last read it"));
    assert!(replace_deleted(canvas_revision(&t.0).unwrap())
        .unwrap_err()
        .contains("no longer exists"));
    assert!(canvas_read(&t.0).unwrap().boards.is_empty());
}

#[test]
fn placement_write_failure_restores_existing_artboard_and_removes_new_one() {
    let t = checkout();
    let existing = write_ui(&t.0, "existing.html", "<p>Previous</p>", None).unwrap();
    let path = t.0.join(DIR).join(&existing.name);
    let original = fs::File::open(&path).unwrap();
    let original_mtime = original.metadata().unwrap().modified().unwrap();
    for name in ["existing.html", "new.html"] {
        let result = with_checkout_lock(&t.0, || {
            let dir = design_dir(&t.0, false)?.unwrap();
            write_with_placement(
                &dir,
                name,
                "<p>Replacement</p>",
                MAX_ARTBOARD as usize,
                None,
                || {
                    assert_eq!(read_unlocked(&t.0, name).unwrap(), "<p>Replacement</p>");
                    Err("Injected canvas write failure".into())
                },
            )
        });
        assert_eq!(
            result.err().as_deref(),
            Some("Injected canvas write failure")
        );
    }
    assert_eq!(read(&t.0, "existing.html").unwrap(), "<p>Previous</p>");
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), original_mtime);
    // Rollback wrote a new file with the original bytes and timestamp.
    assert_ne!(list(&t.0).unwrap()[0].modified, existing.modified);
    drop(original);
    assert!(!t.0.join(DIR).join("new.html").exists());
}

#[test]
fn delete_writes_canvas_without_runtime_modified_key() {
    let t = round9_delete_fixture();
    write(&t.0, "keep.html", "<p>Keep</p>").unwrap();
    let mut canvas = canvas_read(&t.0).unwrap();
    canvas.boards.insert(
        "keep.html".into(),
        BoardPlacement {
            x: 5.0,
            y: 6.0,
            width: None,
            group: None,
            theme: None,
            session_id: None,
            auto: false,
        },
    );
    canvas_save(&t.0, &canvas).unwrap();
    delete(&t.0, "hero.html").unwrap();
    let text = fs::read_to_string(t.0.join(DIR).join("canvas.json")).unwrap();
    let stored: Value = serde_json::from_str(&text).unwrap();
    let object = stored.as_object().unwrap();
    assert!(!object.contains_key("modified"), "{text}");
    assert!(!object.contains_key("checkoutId"), "{text}");
    let boards = object["boards"].as_object().unwrap();
    assert!(!boards.contains_key("hero.html"));
    assert!(boards.contains_key("keep.html"));
}

#[test]
fn round5_corrupt_canvas_refuses_deltas_and_survives_deletes() {
    let t = checkout();
    write(&t.0, "home", "<p>home</p>").unwrap();
    write(&t.0, "away", "<p>away</p>").unwrap();
    let path = t.0.join(DIR).join("canvas.json");
    fs::write(&path, "{broken").unwrap();
    let placement = BoardPlacement {
        x: 12.0,
        y: 34.0,
        width: None,
        group: None,
        theme: None,
        session_id: None,
        auto: false,
    };
    // With boards on disk a delta cannot replace the damaged file with an unowned canvas.
    let error = canvas_save_delta(
        &t.0,
        &serde_json::from_value(json!({"home.html": placement})).unwrap(),
    )
    .unwrap_err();
    assert!(error.contains("canvas.json is unreadable"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"{broken");
    // Deleting a board keeps the damaged canvas.json too, as it keeps a damaged comments.json.
    delete(&t.0, "away").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"{broken");
    assert_eq!(list(&t.0).unwrap().len(), 1);
    assert!(!t.0.join(DIR).join(CANVAS_BACKUP).exists());
    // A full canvas save is the explicit recovery: it backs the damaged bytes up first.
    let canvas = CanvasState {
        boards: BTreeMap::from([("home.html".to_owned(), placement)]),
        ..CanvasState::default()
    };
    let revision = canvas_revision(&t.0).unwrap();
    let warning = with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &canvas, Some(revision)))
        .unwrap()
        .warning
        .unwrap();
    assert!(
        warning.contains(&format!("{DIR}/{CANVAS_BACKUP}")),
        "{warning}"
    );
    assert_eq!(
        fs::read(t.0.join(DIR).join(CANVAS_BACKUP)).unwrap(),
        b"{broken"
    );
    assert_eq!(canvas_read(&t.0).unwrap().boards["home.html"].x, 12.0);
    // Once the last board is gone a delta may repair the canvas (nothing is owned).
    fs::write(&path, "{again").unwrap();
    delete(&t.0, "home").unwrap();
    assert!(list(&t.0).unwrap().is_empty());
    canvas_save_delta(&t.0, &BTreeMap::new()).unwrap();
    assert!(canvas_read(&t.0).unwrap().boards.is_empty());
    // The first backup is never clobbered by a later recovery.
    assert_eq!(
        fs::read(t.0.join(DIR).join(CANVAS_BACKUP)).unwrap(),
        b"{broken"
    );
}

#[test]
fn round4_canvas_delta_preserves_agent_placements() {
    let t = checkout();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({
            "name": "home", "html": "<p>Home</p>", "width": 390
        }),
    )
    .unwrap();
    let mut stale = canvas_read(&t.0).unwrap();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({
            "name": "new", "html": "<p>New</p>", "width": 800,
            "group": "Agent", "theme": "dark"
        }),
    )
    .unwrap();
    let agent = serde_json::to_value(&canvas_read(&t.0).unwrap().boards["new.html"]).unwrap();
    let home = stale.boards.get_mut("home.html").unwrap();
    home.x = 75.0;
    home.y = 125.0;
    let expected = serde_json::to_value(&*home).unwrap();
    canvas_save_delta(
        &t.0,
        &serde_json::from_value(json!({"home.html": home})).unwrap(),
    )
    .unwrap();
    let saved = canvas_read(&t.0).unwrap();
    assert_eq!(
        serde_json::to_value(&saved.boards["home.html"]).unwrap(),
        expected
    );
    assert_eq!(
        serde_json::to_value(&saved.boards["new.html"]).unwrap(),
        agent
    );
}

#[test]
fn round4_canvas_delta_removes_only_requested_boards_and_validates_atomically() {
    let t = checkout();
    let placement = BoardPlacement {
        x: 10.0,
        y: 20.0,
        width: Some(390.0),
        group: None,
        theme: None,
        session_id: None,
        auto: false,
    };
    for name in ["home.html", "other.html", "invalid.html"] {
        write(&t.0, name, "").unwrap();
    }
    canvas_save_delta(
        &t.0,
        &serde_json::from_value(json!({"home.html": placement, "other.html": placement})).unwrap(),
    )
    .unwrap();
    canvas_save_delta(
        &t.0,
        &BTreeMap::from([("home.html".into(), None), ("missing.html".into(), None)]),
    )
    .unwrap();
    let saved = canvas_read(&t.0).unwrap();
    assert_eq!(saved.boards.len(), 1);
    assert_eq!(
        serde_json::to_value(&saved.boards["other.html"]).unwrap(),
        serde_json::to_value(&placement).unwrap()
    );
    let before = fs::read(t.0.join(DIR).join("canvas.json")).unwrap();
    let invalid = BoardPlacement {
        width: Some(199.0),
        ..placement
    };
    assert!(canvas_save_delta(
        &t.0,
        &serde_json::from_value(json!({"other.html": null, "invalid.html": invalid})).unwrap()
    )
    .is_err());
    assert_eq!(fs::read(t.0.join(DIR).join("canvas.json")).unwrap(), before);
}

#[test]
fn studio_ui_write_versions_limits_delete_cleanup_and_canvas_bounds() {
    let t = checkout();
    let saved = write(&t.0, "home", "old").unwrap();
    assert!(write_ui(
        &t.0,
        "home",
        "conflict",
        Some(saved.modified.wrapping_add(1))
    )
    .unwrap_err()
    .contains("conflict"));
    assert_eq!(read(&t.0, "home").unwrap(), "old");
    write_ui(
        &t.0,
        "home",
        &"x".repeat(MAX_TOOL_ARTBOARD + 1),
        Some(saved.modified),
    )
    .unwrap();
    assert!(write(&t.0, "home", &"x".repeat(MAX_TOOL_ARTBOARD + 1)).is_err());
    assert!(write_ui(&t.0, "home", &"x".repeat(MAX_ARTBOARD as usize + 1), None).is_err());
    assert!(write_ui(&t.0, "missing", "x", Some(0)).is_err());
    let other = Comment {
        artboard: "other.html".into(),
        ..comment("other")
    };
    write(&t.0, "other.html", "").unwrap();
    save_comments(&t.0, &[comment("c1"), other.clone()]).unwrap();
    delete(&t.0, "home").unwrap();
    assert_eq!(comments(&t.0).unwrap(), vec![other]);
    let mut canvas = CanvasState::default();
    canvas.boards.insert(
        "small.html".into(),
        BoardPlacement {
            x: 0.0,
            y: 0.0,
            width: Some(200.0),
            group: None,
            theme: None,
            session_id: None,
            auto: false,
        },
    );
    write(&t.0, "small.html", "").unwrap();
    canvas_save(&t.0, &canvas).unwrap();
    canvas.boards.get_mut("small.html").unwrap().width = Some(199.0);
    assert!(canvas_save(&t.0, &canvas).is_err());
    let source = include_str!("../ipc.rs");
    let body = source
        .split("pub async fn design_canvas_save(")
        .nth(1)
        .unwrap()
        .split("#[tauri::command]")
        .next()
        .unwrap();
    // A Studio canvas save tells other views (thread cards) to refresh, as writes do.
    assert!(body.contains("ChangeKind::Canvas"));
}

#[test]
fn studio_canvas_placements_and_delete() {
    let t = checkout();
    let args = json!({"name":"home","html":"<main>Hello</main>","group":"Screens","theme":"dark","width":390});
    validate("pandacode_design_write", &args).unwrap();
    tool(&t.0, "pandacode_design_write", &args).unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards["home.html"].width, Some(390.0));
    assert_eq!(canvas.boards["home.html"].group.as_deref(), Some("Screens"));
    let inspected = tool(&t.0, "pandacode_design_inspect", &json!({"name":"home"})).unwrap();
    assert!(inspected["score"].as_u64().unwrap() <= 100);
    delete(&t.0, "home").unwrap();
    assert!(list(&t.0).unwrap().is_empty() && canvas_read(&t.0).unwrap().boards.is_empty());
    assert!(validate(
        "pandacode_design_screenshot",
        &json!({"name":"home","width":4294967686u64})
    )
    .is_err());
}

#[test]
fn round2_corrupt_canvas_write_places_only_a_board_into_an_empty_folder() {
    let t = checkout();
    fs::create_dir_all(t.0.join(DIR)).unwrap();
    for data in [b"not json".as_slice(), &[0xff]] {
        // Each round creates the board afresh under a corrupt canvas.
        let _ = fs::remove_file(t.0.join(DIR).join("home.html"));
        fs::write(t.0.join(DIR).join("canvas.json"), data).unwrap();
        let placed = tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home", "html":"<p>Hello</p>"}),
        )
        .unwrap();
        assert!(placed["warning"].as_str().unwrap().contains("canvas.json"));
        assert!(canvas_read(&t.0).unwrap().boards.contains_key("home.html"));

        // Once the board exists, another damaged layout blocks even revisioned edits.
        fs::write(t.0.join(DIR).join("canvas.json"), data).unwrap();
        let modified = placed["saved"]["modified"].as_u64().unwrap();
        let error = tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home", "html":"<p>Again</p>","width":390,"expected_modified":modified}),
        )
        .unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
        assert_eq!(read(&t.0, "home").unwrap(), "<p>Hello</p>");
        assert_eq!(fs::read(t.0.join(DIR).join("canvas.json")).unwrap(), data);
        let canvas = canvas_read(&t.0).unwrap();
        assert!(canvas.corrupt && canvas.boards.is_empty());
        let _ = fs::remove_file(t.0.join(DIR).join(CANVAS_BACKUP));
    }
}

#[test]
fn canvas_saves_keep_or_clear_board_threads_explicitly() {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>"}),
        Some("thread-1"),
    )
    .unwrap();
    // A full save from a client that does not know about threads keeps them.
    let mut canvas = canvas_read(&t.0).unwrap();
    let moved = BoardPlacement {
        x: 500.0,
        session_id: None,
        ..canvas.boards["home.html"].clone()
    };
    canvas.boards.insert("home.html".into(), moved);
    canvas_save(&t.0, &canvas).unwrap();
    let stored = &canvas_read(&t.0).unwrap().boards["home.html"];
    assert_eq!(
        (stored.x, stored.session_id.as_deref()),
        (500.0, Some("thread-1"))
    );

    // Delta updates move boards without touching the thread, check it as an
    // expected field, and can neither clear nor rewrite it.
    let updates = |value: Value| serde_json::from_value::<PlacementUpdates>(value).unwrap();
    canvas_save_delta(&t.0, &updates(json!({"home.html": {"x": 40}}))).unwrap();
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home.html"]
            .session_id
            .as_deref(),
        Some("thread-1")
    );
    assert!(canvas_save_delta(
        &t.0,
        &updates(json!({"home.html": {"sessionId": null, "expected": {"sessionId": "thread-9"}}}))
    )
    .unwrap_err()
    .contains("conflict"));
    canvas_save_delta(
        &t.0,
        &updates(json!({"home.html": {"sessionId": null, "expected": {"sessionId": "thread-1"}}})),
    )
    .unwrap();
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home.html"]
            .session_id
            .as_deref(),
        Some("thread-1")
    );
    canvas_save_delta(
        &t.0,
        &updates(json!({"home.html": {"sessionId": "bad id"}})),
    )
    .unwrap();
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home.html"]
            .session_id
            .as_deref(),
        Some("thread-1")
    );
}

#[test]
fn revisioned_agent_writes_wait_for_layout_repair() {
    let t = checkout();
    let write_as = |args: Value, session: &str| {
        tool_for_session(&t.0, "pandacode_design_write", &args, Some(session))
    };
    write_as(json!({"name":"a","html":"<p id=\"t\">A</p>"}), "thread-1").unwrap();
    let b = write_as(json!({"name":"b","html":"<p>B</p>"}), "thread-2").unwrap();
    let canvas_path = t.0.join(DIR).join("canvas.json");
    let backup_path = t.0.join(DIR).join(CANVAS_BACKUP);
    let corrupt = b"<<<<<<< ours\n{\"boards\":{}}\n=======\n>>>>>>> theirs\n";
    fs::write(&canvas_path, corrupt).unwrap();
    // Reads report the damage instead of failing, with the damaged file's revision.
    let damaged = canvas_read(&t.0).unwrap();
    assert!(damaged.corrupt && damaged.boards.is_empty());
    assert_eq!(damaged.modified, Some(canvas_revision_of_file(&t.0)));
    assert_eq!(serde_json::to_value(&damaged).unwrap()["corrupt"], true);

    // Even the creator cannot establish ownership while the layout is unreadable.
    let error = write_as(
        json!({"name":"b","html":"<p>B2</p>","expected_modified":b["saved"]["modified"]}),
        "thread-2",
    )
    .unwrap_err();
    assert!(error.contains("Reset layout in Design Studio"), "{error}");
    assert_eq!(read(&t.0, "b").unwrap(), "<p>B</p>");
    assert_eq!(fs::read(&canvas_path).unwrap(), corrupt);
    assert!(!backup_path.exists());

    // So thread 2 still cannot blindly write or patch thread 1's board.
    for name in ["a", "A"] {
        let error = write_as(json!({"name":name,"html":"<p>Blind</p>"}), "thread-2").unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
        let error = tool_for_session(
            &t.0,
            "pandacode_design_patch",
            &json!({"name":name,"operations":[{"action":"set_text","selector":"#t","value":"X"}]}),
            Some("thread-2"),
        )
        .unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
    }
    assert_eq!(read(&t.0, "a").unwrap(), "<p id=\"t\">A</p>");
    assert_eq!(fs::read(&canvas_path).unwrap(), corrupt);

    // An explicit full save (Reset layout) backs the bytes up and recovers cleanly.
    let placement = BoardPlacement {
        x: 1.0,
        y: 2.0,
        width: None,
        group: None,
        theme: None,
        session_id: Some("thread-2".into()),
        auto: false,
    };
    let reset = CanvasState {
        boards: BTreeMap::from([("a.html".to_owned(), placement)]),
        ..CanvasState::default()
    };
    let warning = with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &reset, damaged.modified))
        .unwrap()
        .warning
        .unwrap();
    assert!(
        warning.contains(&format!("{DIR}/{CANVAS_BACKUP}")),
        "{warning}"
    );
    assert_eq!(fs::read(&backup_path).unwrap(), corrupt);
    let recovered = canvas_read(&t.0).unwrap();
    assert!(!recovered.corrupt);
    assert_eq!(recovered.boards["a.html"].x, 1.0);
    // Unrecoverable attribution is cleared, never taken from the caller.
    assert_eq!(recovered.boards["a.html"].session_id, None);
    assert!(!fs::read_to_string(&canvas_path)
        .unwrap()
        .contains("corrupt"));
}

#[test]
fn stale_placement_and_delete_leave_a_case_distinct_sibling_untouched() {
    let t = checkout();
    write(&t.0, "home", "<p>Sibling</p>").unwrap();
    let folder = t.0.join(DIR);
    // Where both names can coexist, start with both and remove the listed one.
    if !folder.join("Home.html").exists() {
        fs::write(folder.join("Home.html"), b"\xff").unwrap();
        assert!(list(&t.0)
            .unwrap()
            .iter()
            .any(|board| board.name == "Home.html"));
        fs::remove_file(folder.join("Home.html")).unwrap();
    }
    let canvas = br#"{"boards":{"Home.html":{"x":1,"y":2,"sessionId":"stale"},"home.html":{"x":20,"y":30}}}"#;
    fs::write(folder.join("canvas.json"), canvas).unwrap();
    for patch in [json!({"x": 900}), Value::Null] {
        let updates = serde_json::from_value(json!({"Home.html": patch})).unwrap();
        canvas_save_delta(&t.0, &updates).unwrap();
        assert_eq!(fs::read(folder.join("canvas.json")).unwrap(), canvas);
    }
    let stale_reset: CanvasState =
        serde_json::from_value(json!({"boards":{"Home.html":{"x":900,"y":0}}})).unwrap();
    let revision = canvas_revision(&t.0).unwrap();
    assert!(with_checkout_lock(&t.0, || {
        canvas_save_checked(&t.0, &stale_reset, Some(revision))
    })
    .is_err());
    assert!(delete(&t.0, "Home.html").is_err());
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>Sibling</p>");
    // The unreadable-board delete path also requires the stored filename.
    fs::write(folder.join("home.html"), b"\xff").unwrap();
    assert!(delete(&t.0, "Home.html").is_err());
    assert_eq!(fs::read(folder.join("home.html")).unwrap(), b"\xff");
    assert_eq!(fs::read(folder.join("canvas.json")).unwrap(), canvas);

    write(&t.0, "away", "<p>Another board</p>").unwrap();
    let mixed =
        serde_json::from_value(json!({"Home.html":{"x":900}, "away.html":{"x":42}})).unwrap();
    canvas_save_delta(&t.0, &mixed).unwrap();
    let saved = canvas_read(&t.0).unwrap();
    assert_eq!(saved.boards["home.html"].x, 20.0);
    assert!(saved.boards["home.html"].session_id.is_none());
    assert_eq!(saved.boards["away.html"].x, 42.0);
}

#[test]
fn no_op_deltas_never_create_the_design_folder() {
    let t = checkout();
    let updates = |value: Value| serde_json::from_value::<PlacementUpdates>(value).unwrap();
    canvas_save_delta(&t.0, &BTreeMap::new()).unwrap();
    canvas_save_delta(
        &t.0,
        &updates(json!({"missing.html": null, "other.html": {"x": 1, "y": 2}})),
    )
    .unwrap();
    assert!(!t.0.join(DIR).exists());
    assert!(canvas_save_delta(&t.0, &updates(json!({"../x.html": null}))).is_err());
}

#[test]
fn oversized_canvas_reads_corrupt_and_reset_layout_moves_it_aside() {
    let t = checkout();
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Home</p>"}),
        Some("thread-a"),
    )
    .unwrap();
    let canvas_path = t.0.join(DIR).join("canvas.json");
    let backup_path = t.0.join(DIR).join(CANVAS_BACKUP);
    let oversized = vec![b'x'; MAX_CANVAS_BACKUP as usize + 1];
    fs::write(&canvas_path, &oversized).unwrap();

    // Readable as a corrupt canvas with a stable, metadata-derived revision.
    let damaged = canvas_read(&t.0).unwrap();
    assert!(damaged.corrupt);
    assert!(damaged.boards.is_empty());
    assert!(damaged.modified.is_some_and(|revision| revision != 0));
    assert!(damaged
        .warning
        .as_deref()
        .is_some_and(|w| w.contains("canvas.json")));
    assert_eq!(canvas_read(&t.0).unwrap().modified, damaged.modified);

    // Blind agent writes over the existing board fail closed.
    for session in ["thread-a", "thread-b"] {
        let error = tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home","html":"<p>Blind</p>"}),
            Some(session),
        )
        .unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
    }
    assert_eq!(read(&t.0, "home").unwrap(), "<p>Home</p>");

    // Reset layout needs the damaged file's revision, then moves it aside unread.
    let reset = CanvasState {
        boards: BTreeMap::from([(
            "home.html".to_owned(),
            BoardPlacement {
                x: 5.0,
                y: 6.0,
                width: None,
                group: None,
                theme: None,
                session_id: None,
                auto: false,
            },
        )]),
        ..CanvasState::default()
    };
    assert!(with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &reset, Some(1))).is_err());
    let warning = with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &reset, damaged.modified))
        .unwrap()
        .warning
        .unwrap();
    assert!(
        warning.contains(&format!("moved to {DIR}/{CANVAS_BACKUP}")),
        "{warning}"
    );
    assert_eq!(
        fs::metadata(&backup_path).unwrap().len(),
        oversized.len() as u64
    );
    let recovered = canvas_read(&t.0).unwrap();
    assert!(!recovered.corrupt);
    assert!(recovered.warning.is_none());
    assert_eq!(recovered.boards["home.html"].x, 5.0);

    // A second oversized file is replaced while the first backup is kept.
    fs::write(&canvas_path, vec![b'y'; MAX_CANVAS_BACKUP as usize + 2]).unwrap();
    let damaged = canvas_read(&t.0).unwrap();
    assert!(damaged.corrupt);
    let warning = with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &reset, damaged.modified))
        .unwrap()
        .warning
        .unwrap();
    assert!(warning.contains("earlier backup"), "{warning}");
    assert_eq!(fs::read(&backup_path).unwrap(), oversized);
    assert!(!canvas_read(&t.0).unwrap().corrupt);
}

#[test]
fn oversized_canvas_in_an_empty_folder_is_moved_aside_by_the_first_write() {
    let t = checkout();
    fs::create_dir_all(t.0.join(DIR)).unwrap();
    let oversized = vec![b'x'; MAX_CANVAS_BACKUP as usize + 1];
    fs::write(t.0.join(DIR).join("canvas.json"), &oversized).unwrap();
    let saved = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Home</p>"}),
        Some("thread-a"),
    )
    .unwrap();
    let warning = saved["warning"].as_str().unwrap();
    assert!(warning.contains(CANVAS_BACKUP), "{warning}");
    assert_eq!(
        fs::read(t.0.join(DIR).join(CANVAS_BACKUP)).unwrap(),
        oversized
    );
    let canvas = canvas_read(&t.0).unwrap();
    assert!(!canvas.corrupt);
    assert_eq!(
        canvas.boards["home.html"].session_id.as_deref(),
        Some("thread-a")
    );
}

#[test]
fn displaced_design_directory_retains_quarantined_originals() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let folder = t.0.join(DIR);
    let moved = t.0.join("old-design");
    let oversized = vec![b'x'; 8 * 1024 * 1024 + 1];
    fs::write(folder.join("system.md"), &oversized).unwrap();
    dir.begin_transaction(&[("system.md", "Planned rules")])
        .unwrap();
    let journal = dir.recovery_path().unwrap();
    drop(dir);
    fs::rename(&folder, &moved).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("system.md"), "Replacement directory").unwrap();
    write(&t.0, "probe", "<p/>").unwrap();
    assert_eq!(
        fs::read_to_string(folder.join("system.md")).unwrap(),
        "Replacement directory"
    );
    assert!(journal.exists());

    fs::remove_dir_all(&folder).unwrap();
    fs::rename(&moved, &folder).unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    assert_eq!(
        sweep_leftovers_at(&dir, std::time::SystemTime::now() + STALE_LEFTOVER_AGE * 2),
        0
    );
    write(&t.0, "restored", "<p/>").unwrap();
    assert_eq!(fs::read(folder.join("system.md")).unwrap(), oversized);
    assert!(!journal.exists());
}

#[test]
fn interrupted_publication_restores_the_displaced_original() {
    for transaction in [false, true] {
        let t = checkout();
        let dir = design_dir(&t.0, true).unwrap().unwrap();
        dir.write_atomic("system.md", b"original").unwrap();
        if transaction {
            dir.begin_transaction(&[("system.md", "planned")]).unwrap();
        }
        let expected = dir.live_revision("system.md").unwrap();
        let folder = t.0.join(DIR);
        let live = folder.join("system.md");
        let original = dir.stat_file("system.md").unwrap().unwrap().key.unwrap();
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            BEFORE_RECOVERY_PUBLICATION.with_borrow_mut(|hook| {
                *hook = Some(Box::new(|_| panic!("simulated crash after displacement")));
            });
            dir.with_guarded_destination(
                "system.md",
                &expected,
                || "unexpected conflict".into(),
                || unreachable!(),
            )
            .unwrap();
        }));
        assert!(crash.is_err());
        assert!(!live.exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        let journal = dir.recovery_path().unwrap();
        assert!(journal.exists());
        drop(dir);

        let dir = design_dir(&t.0, false).unwrap().unwrap();
        dir.recover_transaction().unwrap();
        assert_eq!(fs::read(live).unwrap(), b"original");
        let restored = dir.stat_file("system.md").unwrap().unwrap().key.unwrap();
        assert_eq!(
            restored,
            FileKey {
                ctime: restored.ctime,
                ..original
            }
        );
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
        assert!(!journal.exists());
    }
}

#[test]
fn round_fix_writes_past_100_placements_save_existing_boards_unplaced() {
    assert_eq!(
        PLACEMENTS_FULL_SAVED_UNPLACED,
        "Design folder already has 100 placed boards; saved the artboard without adding a \
         canvas placement."
    );
    assert_eq!(
        PLACEMENTS_FULL,
        "Design folder already has 100 placed artboards; delete or archive an unused board \
         before adding another."
    );
    // 101 boards, the first 100 placed: rewriting the unplaced one saves its HTML.
    let t = round_fix_boards(101, 100);
    let canvas_before = fs::read(t.0.join(DIR).join("canvas.json")).unwrap();
    let saved = tool_current(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "b100", "html": "<p>Updated</p>"}),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(t.0.join(DIR).join("b100.html")).unwrap(),
        "<p>Updated</p>"
    );
    assert!(saved["saved"].get("placement").is_none());
    assert!(saved["warning"]
        .as_str()
        .unwrap()
        .contains(PLACEMENTS_FULL_SAVED_UNPLACED));
    assert_eq!(
        fs::read(t.0.join(DIR).join("canvas.json")).unwrap(),
        canvas_before
    );
    // The Studio path saves it unplaced too.
    let saved = write_ui_checked(&t.0, "b100", "<p>UI</p>", None, None, Some(true), None).unwrap();
    assert!(saved.placement.is_none());
    // A placed board is still rewritten normally.
    tool_current(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "b000", "html": "<p>Placed</p>"}),
    )
    .unwrap();

    // 100 placed boards: a new board is refused with an actionable error, nothing written.
    let t = round_fix_boards(100, 100);
    let error = tool_current(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "extra", "html": "<p/>"}),
    )
    .unwrap_err();
    assert_eq!(error, PLACEMENTS_FULL);
    assert!(!t.0.join(DIR).join("extra.html").exists());
}

#[test]
fn round_fix_delete_succeeds_with_more_than_100_live_placements() {
    let t = round_fix_boards(102, 102);
    assert_eq!(canvas_read(&t.0).unwrap().boards.len(), 102);
    delete(&t.0, "b000").unwrap();
    assert!(!t.0.join(DIR).join("b000.html").exists());
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.len(), 101);
    assert!(!canvas.boards.contains_key("b000.html"));
    delete(&t.0, "b001").unwrap();
    assert_eq!(canvas_read(&t.0).unwrap().boards.len(), 100);
    // Back under the cap, placement writes work again.
    tool_current(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "b002", "html": "<p/>", "group": "Flow"}),
    )
    .unwrap();
}

#[test]
fn round_fix_canvas_read_warns_when_artboards_exceed_the_cap() {
    let t = round_fix_boards(100, 0);
    assert!(canvas_read(&t.0).unwrap().warning.is_none());
    fs::write(t.0.join(DIR).join("b100.html"), "<p/>").unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.warning.as_deref(), Some(ARTBOARDS_OVERFLOW));
    let (listed, overflow) = list_with_overflow(&t.0).unwrap();
    assert_eq!(listed.len(), MAX_ARTBOARDS);
    assert!(overflow);

    // Appended to an existing canvas warning, still bounded.
    fs::write(
        t.0.join(DIR).join("canvas.json"),
        r#"{"boards":{"b000.html":{"x":0,"y":0,"width":"wide"}},"extra":1}"#,
    )
    .unwrap();
    let warning = canvas_read(&t.0).unwrap().warning.unwrap();
    assert!(warning.starts_with("Repaired 1 malformed"), "{warning}");
    assert!(warning.ends_with(ARTBOARDS_OVERFLOW), "{warning}");
    assert!(warning.len() <= MAX_WARNING);
    // A corrupt canvas keeps its own warning first.
    fs::write(t.0.join(DIR).join("canvas.json"), "{").unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(canvas.corrupt);
    let warning = canvas.warning.unwrap();
    assert!(warning.starts_with("Invalid canvas.json"), "{warning}");
    assert!(warning.ends_with(ARTBOARDS_OVERFLOW), "{warning}");
}

#[test]
fn recreating_a_board_under_a_stale_placement_drops_its_old_metadata() {
    let t = checkout();
    let html = r#"<meta name="artboard-width" content="400">"#;
    write(&t.0, "Home.html", html).unwrap();
    let updates = serde_json::from_value(json!({
        "Home.html": {"width": 600, "group": "Old screens", "theme": "dark"}
    }))
    .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let stale = &canvas_read(&t.0).unwrap().boards["Home.html"];
    assert_eq!(stale.width, Some(600.0));
    assert_eq!(stale.group.as_deref(), Some("Old screens"));
    assert_eq!(stale.theme, Some(BoardTheme::Dark));

    // Deleted outside Design: canvas.json keeps a stale placement.
    fs::remove_file(t.0.join(DIR).join("Home.html")).unwrap();
    // A case variant of the stale name recreates the board.
    let placed = write_ui_checked(&t.0, "home", html, None, Some(true), Some(true), None)
        .unwrap()
        .placement
        .unwrap();
    assert_eq!(placed.width, None);
    assert_eq!(placed.group, None);
    assert_eq!(placed.theme, None);
    assert_eq!(placed.session_id, None);

    let canvas = canvas_read(&t.0).unwrap();
    let keys: Vec<_> = canvas
        .boards
        .keys()
        .filter(|key| key.eq_ignore_ascii_case("home.html"))
        .collect();
    assert_eq!(keys.len(), 1, "{keys:?}");
    let saved = &canvas.boards[keys[0].as_str()];
    assert_eq!((saved.x, saved.y), (placed.x, placed.y));
    assert_eq!(saved.width, None);
    assert_eq!(saved.group, None);
    assert_eq!(saved.theme, None);
}

#[test]
fn agent_recreate_drops_stale_placement_metadata() {
    let t = checkout();
    let html = r#"<meta name="artboard-width" content="400">"#;
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "Home.html", "html": html, "width": 600, "group": "Old screens", "theme": "dark"}),
    )
    .unwrap();
    let stale = &canvas_read(&t.0).unwrap().boards["Home.html"];
    assert_eq!(stale.width, Some(600.0));
    assert_eq!(stale.group.as_deref(), Some("Old screens"));
    assert_eq!(stale.theme, Some(BoardTheme::Dark));

    fs::remove_file(t.0.join(DIR).join("Home.html")).unwrap();
    let result = tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home", "html": html}),
    )
    .unwrap();
    let name = result["saved"]["name"].as_str().unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.len(), 1);
    let placement = &canvas.boards[name];
    assert_eq!(placement.width, None);
    assert_eq!(placement.group, None);
    assert_eq!(placement.theme, None);
}

#[test]
fn recreating_a_board_keeps_the_requested_spelling_over_a_stale_placement() {
    for studio in [false, true] {
        let t = checkout();
        tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"Checkout.html","html":"<p>Old</p>","group":"Flow"}),
        )
        .unwrap();
        assert!(canvas_read(&t.0)
            .unwrap()
            .boards
            .contains_key("Checkout.html"));
        // Deleted outside Design: the placement goes stale.
        fs::remove_file(t.0.join(DIR).join("Checkout.html")).unwrap();
        let saved = if studio {
            with_checkout_lock(&t.0, || {
                write_ui_checked_unlocked(
                    &t.0,
                    "checkout.html",
                    "<p>New</p>",
                    None,
                    None,
                    Some(true),
                    None,
                    None,
                )
            })
            .unwrap()
            .name
        } else {
            let result = tool(
                &t.0,
                "pandacode_design_write",
                &json!({"name":"checkout.html","html":"<p>New</p>"}),
            )
            .unwrap();
            result["saved"]["name"].as_str().unwrap().to_owned()
        };
        assert_eq!(saved, "checkout.html", "studio {studio}");
        let names = design_dir(&t.0, false).unwrap().unwrap().names().unwrap();
        assert!(names.iter().any(|n| n == "checkout.html"), "{names:?}");
        assert!(!names.iter().any(|n| n == "Checkout.html"), "{names:?}");
        let boards = canvas_read(&t.0).unwrap().boards;
        assert!(boards.contains_key("checkout.html"), "{boards:?}");
        assert!(!boards.contains_key("Checkout.html"), "{boards:?}");
    }
}

#[test]
fn invalid_placement_delta_keeps_corrupt_canvas_in_place() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    let damaged = vec![b'x'; MAX_CANVAS_BACKUP as usize + 1];
    let live = dir.join("canvas.json");
    fs::write(&live, &damaged).unwrap();
    let modified = fs::metadata(&live).unwrap().modified().unwrap();
    for invalid in [
        json!({"../home.html": {"width":390}}),
        json!({"home.html": {"width":1}}),
        json!({"home.html": {"unknown":true}}),
    ] {
        let updates = serde_json::from_value(invalid).unwrap();
        assert!(canvas_save_delta(&t.0, &updates).is_err());
        assert_eq!(fs::read(&live).unwrap(), damaged);
        assert_eq!(fs::metadata(&live).unwrap().modified().unwrap(), modified);
        assert!(!dir.join(CANVAS_BACKUP).exists());
    }
}

#[test]
fn invalid_new_artboard_keeps_corrupt_canvas_in_place() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    let damaged = vec![b'x'; MAX_CANVAS_BACKUP as usize + 1];
    fs::write(dir.join("canvas.json"), &damaged).unwrap();
    for error in [
        tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home", "html":"<p>\0</p>"}),
        )
        .unwrap_err(),
        write_ui_checked(&t.0, "home", "\0", None, None, Some(true), None).unwrap_err(),
    ] {
        assert_eq!(error, "Artboard HTML must be text.");
        assert_eq!(fs::read(dir.join("canvas.json")).unwrap(), damaged);
        assert!(!dir.join(CANVAS_BACKUP).exists());
    }
}

#[test]
#[cfg(unix)]
fn failed_artboard_creation_restores_oversized_canvas_and_keeps_earlier_backup() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    let backup = dir.join(CANVAS_BACKUP);
    fs::write(&backup, "Earlier damage").unwrap();
    let live = dir.join("canvas.json");
    let damaged = vec![b'x'; MAX_CANVAS_BACKUP as usize + 1];
    fs::write(&live, &damaged).unwrap();
    let modified = fs::metadata(&live).unwrap().modified().unwrap();
    let result = with_atomic_write_hook(
        Box::new(|name, published| {
            if name == "home.html" && !published {
                return Err("Injected artboard write failure".into());
            }
            Ok(())
        }),
        || {
            tool(
                &t.0,
                "pandacode_design_write",
                &json!({"name":"home","html":"<p>New</p>"}),
            )
        },
    );
    assert_eq!(result.unwrap_err(), "Injected artboard write failure");
    assert!(fs::read(&live).unwrap() == damaged);
    assert_eq!(fs::metadata(&live).unwrap().modified().unwrap(), modified);
    assert_eq!(fs::read_to_string(&backup).unwrap(), "Earlier damage");
    assert!(!dir.join("home.html").exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn preview_placement_keeps_live_case_siblings_apart() {
    let t = checkout();
    write(&t.0, "home", "<p>Lower</p>").unwrap();
    let dir = t.0.join(DIR);
    fs::write(
        dir.join("canvas.json"),
        r#"{"boards":{"home.html":{"x":0,"y":0,"width":390}}}"#,
    )
    .unwrap();
    assert_eq!(
        preview_snapshot(&t.0, "Home")
            .unwrap()
            .placement
            .unwrap()
            .width,
        Some(390.0)
    );
    let upper = dir.join("Home.html");
    if upper.exists() {
        return; // Case-insensitive volume.
    }
    fs::write(upper, "<p>Upper</p>").unwrap();
    assert!(preview_snapshot(&t.0, "Home").unwrap().placement.is_none());
    assert_eq!(
        preview_snapshot(&t.0, "home")
            .unwrap()
            .placement
            .unwrap()
            .width,
        Some(390.0)
    );
}

#[test]
fn canvas_delta_expected_absent_guards_against_concurrent_placement() {
    let t = checkout();
    write(&t.0, "home", "<h1>Home</h1>").unwrap();
    assert!(canvas_read(&t.0).unwrap().boards.is_empty());

    // `expectedAbsent: true` succeeds when no placement exists yet.
    let place: PlacementUpdates = serde_json::from_value(json!({
        "home.html": {
            "defaultX": 40.0,
            "defaultY": 80.0,
            "expectedAbsent": true,
            "x": 120.0,
            "y": 160.0
        }
    }))
    .unwrap();
    canvas_save_delta(&t.0, &place).unwrap();
    let saved = canvas_read(&t.0).unwrap();
    assert_eq!(saved.boards["home.html"].x, 120.0);
    assert_eq!(saved.boards["home.html"].y, 160.0);

    // Now that a placement exists, another `expectedAbsent: true` delta must conflict.
    let concurrent: PlacementUpdates = serde_json::from_value(json!({
        "home.html": {
            "defaultX": 0.0,
            "defaultY": 0.0,
            "expectedAbsent": true,
            "x": 999.0,
            "y": 999.0
        }
    }))
    .unwrap();
    let err = canvas_save_delta(&t.0, &concurrent).unwrap_err();
    assert_eq!(
        err,
        "Canvas placement conflict: this field changed since the edit."
    );
    let unchanged = canvas_read(&t.0).unwrap();
    assert_eq!(unchanged.boards["home.html"].x, 120.0);
    assert_eq!(unchanged.boards["home.html"].y, 160.0);
}

#[cfg(unix)]
#[test]
fn placed_artboard_keeps_external_edit_after_revision_check() {
    let t = checkout();
    let board = write(&t.0, "home", "<p>Original</p>").unwrap();
    let folder = t.0.join(DIR);
    let path = folder.join("home.html");
    let edited = path.clone();
    AFTER_ARTBOARD_REVISION_CHECK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || {
            fs::write(edited, "<p>External edit</p>").unwrap()
        }));
    });
    let err = write_ui_checked(
        &t.0,
        "home",
        "<p>Attempt</p>",
        Some(board.modified),
        None,
        Some(true),
        None,
    )
    .unwrap_err();
    assert!(err.contains("Artboard conflict"), "{err}");
    assert_eq!(fs::read_to_string(path).unwrap(), "<p>External edit</p>");
    assert!(!folder.join("canvas.json").exists());
}

#[test]
fn automatic_placement_wraps_new_boards_into_rows_of_four() {
    let t = checkout();
    for i in 1..=6 {
        let args = json!({"name": format!("b{i}"), "html": "<main>Board</main>"});
        tool(&t.0, "pandacode_design_write", &args).unwrap();
    }
    let step = 1280.0 + PLACEMENT_GAP;
    // No board declares a height, so the row reserves the 900 px default.
    let row = UNDECLARED_HEIGHT + BOARD_HEADER + PLACEMENT_GAP;
    let expected = [
        (0.0, 0.0),
        (step, 0.0),
        (2.0 * step, 0.0),
        (3.0 * step, 0.0),
        (0.0, row),
        (step, row),
    ];
    for (i, slot) in expected.into_iter().enumerate() {
        assert_eq!(
            placed_at(&t.0, &format!("b{}.html", i + 1)),
            slot,
            "b{}",
            i + 1
        );
    }
}

#[test]
fn placed_height_uses_the_declared_artboard_height_plus_the_header() {
    let declared = r#"<meta name="artboard-height" content="720"><main>Hi</main>"#;
    assert_eq!(placed_height(Some(declared)), 720.0 + BOARD_HEADER);
    let huge = r#"<meta name="artboard-height" content="99999">"#;
    assert_eq!(placed_height(Some(huge)), 6000.0 + BOARD_HEADER);
    assert_eq!(UNDECLARED_HEIGHT, 900.0);
    assert_eq!(
        placed_height(Some("<main>Hi</main>")),
        UNDECLARED_HEIGHT + BOARD_HEADER
    );
    assert_eq!(placed_height(None), UNDECLARED_HEIGHT + BOARD_HEADER);
}

#[test]
fn automatic_placement_never_moves_existing_boards() {
    let t = checkout();
    for name in ["a", "b", "c"] {
        let args = json!({"name": name, "html": "<main>Board</main>"});
        tool(&t.0, "pandacode_design_write", &args).unwrap();
    }
    let mut canvas = canvas_read(&t.0).unwrap();
    let moved = canvas.boards.get_mut("b.html").unwrap();
    (moved.x, moved.y) = (500.0, 9000.0);
    canvas_save(&t.0, &canvas).unwrap();
    let before: Vec<_> = ["a.html", "b.html", "c.html"]
        .map(|board| placed_at(&t.0, board))
        .to_vec();
    assert_eq!(before[1], (500.0, 9000.0));
    for name in ["d", "e"] {
        let args = json!({"name": name, "html": "<main>Board</main>"});
        tool(&t.0, "pandacode_design_write", &args).unwrap();
    }
    let after: Vec<_> = ["a.html", "b.html", "c.html"]
        .map(|board| placed_at(&t.0, board))
        .to_vec();
    assert_eq!(after, before);
    // New boards join the automatic flow from the origin (as a repack would place them),
    // not the moved board's row, and never land on a board not yet repacked (c).
    let step = 1280.0 + PLACEMENT_GAP;
    assert_eq!(placed_at(&t.0, "d.html"), (3.0 * step, 0.0));
    // b is still automatic, so the flow's first row is full (a, c, b, d): e starts the next.
    assert_eq!(
        placed_at(&t.0, "e.html"),
        (0.0, UNDECLARED_HEIGHT + BOARD_HEADER + PLACEMENT_GAP)
    );
}

#[test]
fn canvas_save_args_accept_frontend_delta_and_full_payloads() {
    let t = checkout();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let args = |payload: Value| -> CanvasSaveArgs { serde_json::from_value(payload).unwrap() };
    let run = |save: CanvasSaveArgs| with_checkout_lock(&t.0, || save.run(&t.0));
    // A delta without `canvas`, as the Studio now sends it.
    let delta = args(json!({
        "projectId": "p1",
        "sessionId": "s1",
        "expectedCheckout": "checkout",
        "updates": {"home.html": {"x": 40, "y": 60, "expectedAbsent": true}},
    }));
    assert!(delta.canvas.is_none());
    run(delta).unwrap();
    assert_eq!(placed_at(&t.0, "home.html"), (40.0, 60.0));
    // A delta that still carries the full canvas uses only its updates.
    let modified = canvas_read(&t.0).unwrap().modified.unwrap();
    let delta = args(json!({
        "projectId": "p1",
        "canvas": {"boards": {"home.html": {"x": 999, "y": 999}}},
        "updates": {"home.html": {"x": 80, "y": 60}},
        "expectedModified": modified,
    }));
    run(delta).unwrap();
    assert_eq!(placed_at(&t.0, "home.html"), (80.0, 60.0));
    // A full save (Reset layout) sends the canvas alone.
    let modified = canvas_read(&t.0).unwrap().modified.unwrap();
    let full = args(json!({
        "projectId": "p1",
        "expectedCheckout": "checkout",
        "canvas": {"boards": {"home.html": {"x": 0, "y": 0, "width": 390}}},
        "expectedModified": modified,
    }));
    run(full).unwrap();
    assert_eq!(placed_at(&t.0, "home.html"), (0.0, 0.0));
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home.html"].width,
        Some(390.0)
    );
    // The full canvas keeps its strict shape, and one of the two is required.
    assert!(serde_json::from_value::<CanvasSaveArgs>(
        json!({"canvas": {"boards": {}, "extra": 1}})
    )
    .is_err());
    let neither = args(json!({"projectId": "p1"}));
    assert!(run(neither).unwrap_err().contains("full save"));
}

#[test]
fn no_op_canvas_deltas_leave_canvas_json_alone() {
    let t = checkout();
    let updates = |value: Value| serde_json::from_value::<PlacementUpdates>(value).unwrap();
    let save = |value: Value| {
        with_checkout_lock(&t.0, || canvas_save_delta_unlocked(&t.0, &updates(value), None))
    };
    // No design folder: nothing to place, nothing written, nothing to announce.
    let none = save(json!({"home.html": {"x": 10}})).unwrap();
    assert!(!none.changed);
    assert!(!t.0.join(DIR).exists());
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let first = save(json!({"home.html": {"x": 10, "y": 20}})).unwrap();
    assert!(first.changed);
    let path = t.0.join(DIR).join("canvas.json");
    let (bytes, modified) = (fs::read(&path).unwrap(), fs::metadata(&path).unwrap().modified().unwrap());
    // The same placement again changes nothing: same bytes, file and revision.
    let again = save(json!({"home.html": {"x": 10, "y": 20}})).unwrap();
    assert!(!again.changed);
    assert_eq!(again.modified, first.modified);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    // A real move still writes.
    assert!(save(json!({"home.html": {"x": 30}})).unwrap().changed);
}

#[test]
fn placing_an_already_placed_board_never_moves_it_or_marks_it_auto() {
    let t = checkout();
    let place = |name: &str| {
        with_checkout_lock(&t.0, || {
            write_ui_checked_unlocked(&t.0, name, "<p/>", None, None, Some(true), None, None)
        })
        .unwrap()
    };
    place("home");
    // The user drags it somewhere: no longer automatic.
    let moved = serde_json::from_value::<PlacementUpdates>(json!({"home.html": {"x": 900, "y": 700}})).unwrap();
    with_checkout_lock(&t.0, || canvas_save_delta_unlocked(&t.0, &moved, None)).unwrap();
    let before = canvas_read(&t.0).unwrap().boards["home.html"].clone();
    assert_eq!((before.x, before.y), (900.0, 700.0));
    assert!(!before.auto);
    let saved = place("home");
    assert_eq!(saved.placement.as_ref(), Some(&before));
    assert_eq!(canvas_read(&t.0).unwrap().boards["home.html"], before);
}
