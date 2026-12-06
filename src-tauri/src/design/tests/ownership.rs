//! Thread attribution of boards and the revision every overwrite needs.
use super::*;

#[test]
fn extracted_built_in_properties_have_one_owner() {
    let root = checkout();
    fs::write(
        root.0.join("tokens.css"),
        ":root { --font-body: Inter, sans-serif; --bg: #fff; }",
    )
    .unwrap();
    let mut tokens = extract_system_from_repo(&root.0).unwrap().tokens;
    assert_eq!(tokens.fonts["body"], "Inter, sans-serif");
    assert_eq!(tokens.colors.light["bg"], "#fff");
    assert_eq!(tokens.extra["bg"], "#fff");
    tokens.fonts.insert("body".into(), "Georgia, serif".into());
    tokens.extra.insert("bg".into(), "var(--color-bg)".into());
    let css = compile_tokens(&tokens).unwrap();
    assert_eq!(css.matches("--font-body:").count(), 1);
    assert!(css.contains("--font-body: Georgia, serif;"));
    assert!(css.contains("--bg: var(--color-bg);"));

    tokens.extra.insert("fontBody".into(), "red".into());
    assert!(compile_tokens(&tokens)
        .unwrap()
        .contains("--fontBody: red;"));
    for alias in ["font-body", "color-accent", "dark.color-accent"] {
        tokens.extra.insert(alias.into(), "red".into());
        assert!(check_tokens(&tokens).is_err(), "{alias}");
        assert!(compile_tokens(&tokens).is_err(), "{alias}");
        tokens.extra.remove(alias);
    }
}

#[test]
fn studio_style_patches_preserve_quoted_attribute_content() {
    let html =
        r#"<p id='copy' title='Keep style="font-size:12px" here' style='color:red'>Text</p>"#;
    let ops = serde_json::from_value(
        json!([{"action":"set_style","selector":"p","value":"color:var(--color-text)"}]),
    )
    .unwrap();
    let result = patch_html(html, ops).unwrap();
    assert!(result.contains("title='Keep style=\"font-size:12px\" here'"));
    assert!(!result.contains("style='color:red'"));
    assert!(result.contains("style=\"color:var(--color-text)\""));
}

#[test]
fn thread_writes_refuse_blind_overwrites_of_another_threads_board() {
    let t = checkout();
    let write = |args: Value, thread: Option<&str>| {
        tool_for_session(&t.0, "pandacode_design_write", &args, thread)
    };
    write(
        json!({"name":"landing","html":"<p>A</p>"}),
        Some("thread-a"),
    )
    .unwrap();
    // Another thread, with or without metadata, is refused as a foreign board before any
    // revision check, and told a free name to use instead.
    let foreign = foreign_board_error("landing.html", Some("landing-2.html"));
    for args in [
        json!({"name":"landing","html":"<p>B</p>"}),
        json!({"name":"landing.html","html":"<p>B</p>","group":"G"}),
    ] {
        assert_eq!(write(args, Some("thread-b")).unwrap_err(), foreign);
    }
    // A thread-less writer cannot replace a thread's board either.
    assert_eq!(
        tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"landing","html":"<p>C</p>"})
        )
        .unwrap_err(),
        foreign
    );
    assert_eq!(read(&t.0, "landing.html").unwrap(), "<p>A</p>");
    // The owning thread still needs the revision to overwrite its own board.
    assert!(write(
        json!({"name":"landing","html":"<p>A2</p>"}),
        Some("thread-a")
    )
    .is_err());
    let saved_again = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"landing","html":"<p>A2</p>"}),
        Some("thread-a"),
    )
    .unwrap();
    // Even with the current revision, another thread may not overwrite it.
    assert_eq!(
        write(
            json!({"name":"landing","html":"<p>B</p>","expected_modified":saved_again["saved"]["modified"]}),
            Some("thread-b"),
        )
        .unwrap_err(),
        foreign
    );
    assert_eq!(read(&t.0, "landing.html").unwrap(), "<p>A2</p>");
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["landing.html"]
            .session_id
            .as_deref(),
        Some("thread-a")
    );
    // Unattributed project boards need the revision too.
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"loose","html":"<p/>"}),
    )
    .unwrap();
    assert!(write(json!({"name":"loose","html":"<p>x</p>"}), Some("thread-b")).is_err());
    assert_eq!(read(&t.0, "loose.html").unwrap(), "<p/>");
}

#[test]
fn thread_writes_attribute_new_boards_and_keep_their_thread() {
    let t = checkout();
    let session = |name: &str| canvas_read(&t.0).unwrap().boards[name].session_id.clone();
    let write = |args: Value, thread: Option<&str>| {
        tool_current_for(&t.0, "pandacode_design_write", &args, thread).unwrap()
    };
    let saved = write(
        json!({"name":"home","html":"<p>Hello</p>"}),
        Some("thread-1"),
    );
    assert_eq!(saved["saved"]["placement"]["sessionId"], "thread-1");
    assert_eq!(session("home.html").as_deref(), Some("thread-1"));
    let stored = fs::read_to_string(t.0.join(DIR).join("canvas.json")).unwrap();
    assert!(stored.contains("\"sessionId\": \"thread-1\""), "{stored}");

    // Later writes, metadata changes and patches keep the owner. Another thread is
    // refused even with the revision it inspected.
    let again = write(
        json!({"name":"home","html":"<p>Again</p>"}),
        Some("thread-1"),
    );
    let foreign = foreign_board_error("home.html", Some("home-2.html"));
    assert_eq!(
        tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home","html":"<p>Other</p>","expected_modified":again["saved"]["modified"]}),
            Some("thread-2"),
        )
        .unwrap_err(),
        foreign
    );
    assert_eq!(
        tool_for_session(
            &t.0,
            "pandacode_design_patch",
            &json!({"name":"home","expected_modified":again["saved"]["modified"],
                "operations":[{"action":"replace","find":"Again","value":"Other"}]}),
            Some("thread-2"),
        )
        .unwrap_err(),
        foreign
    );
    let other = write(
        json!({"name":"home","html":"<p>Other</p>","width":390,"group":"Flows","expected_modified":again["saved"]["modified"]}),
        Some("thread-1"),
    );
    let plain = write(
        json!({"name":"home","html":"<p>Plain</p>","expected_modified":other["saved"]["modified"]}),
        Some("thread-1"),
    );
    tool_current_for(
        &t.0,
        "pandacode_design_patch",
        &json!({"name":"home","expected_modified":plain["saved"]["modified"],
            "operations":[{"action":"replace","find":"Plain","value":"Patched"}]}),
        Some("thread-1"),
    )
    .unwrap();
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>Patched</p>");
    let placement = &canvas_read(&t.0).unwrap().boards["home.html"];
    assert_eq!(placement.session_id.as_deref(), Some("thread-1"));
    assert_eq!(placement.width, Some(390.0));
    assert_eq!(placement.group.as_deref(), Some("Flows"));

    // Boards made outside a thread stay unattributed; a thread that later
    // edits one claims nothing.
    tool_current(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"loose","html":"<p/>"}),
    )
    .unwrap();
    assert_eq!(session("loose.html"), None);
    write(
        json!({"name":"loose","html":"<p/>","group":"G"}),
        Some("thread-2"),
    );
    assert_eq!(session("loose.html"), None);

    // The UI placement path attributes only boards it creates.
    with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(
            &t.0,
            "ui",
            "<p/>",
            None,
            None,
            Some(true),
            None,
            Some("thread-3"),
        )
    })
    .unwrap();
    assert_eq!(session("ui.html").as_deref(), Some("thread-3"));
    let saved = with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(
            &t.0,
            "home",
            "<p/>",
            None,
            None,
            Some(true),
            None,
            Some("thread-3"),
        )
    })
    .unwrap();
    assert_eq!(
        saved.placement.unwrap().session_id.as_deref(),
        Some("thread-1")
    );
    assert_eq!(session("home.html").as_deref(), Some("thread-1"));
}

#[test]
fn rewriting_an_unplaced_existing_board_claims_nothing() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("legacy.html"), "<p>v1</p>").unwrap();
    fs::write(dir.join("studio.html"), "<p>v1</p>").unwrap();
    let session = |board: &str| {
        canvas_read(&t.0)
            .unwrap()
            .boards
            .get(board)
            .and_then(|p| p.session_id.clone())
    };

    // The agent tool places the unplaced board but does not attribute it.
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"legacy","html":"<p>v2</p>"}),
        Some("session-b"),
    )
    .unwrap();
    assert!(canvas_read(&t.0)
        .unwrap()
        .boards
        .contains_key("legacy.html"));
    assert_eq!(session("legacy.html"), None);

    // Neither does the Studio placement path.
    let saved = with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(
            &t.0,
            "studio",
            "<p>v2</p>",
            None,
            None,
            Some(true),
            None,
            Some("session-b"),
        )
    })
    .unwrap();
    assert_eq!(saved.placement.unwrap().session_id, None);
    assert_eq!(session("studio.html"), None);

    // Brand-new boards from the same thread are attributed on both paths.
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"fresh","html":"<p/>"}),
        Some("session-b"),
    )
    .unwrap();
    assert_eq!(session("fresh.html").as_deref(), Some("session-b"));
    with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(
            &t.0,
            "fresh-ui",
            "<p/>",
            None,
            None,
            Some(true),
            None,
            Some("session-b"),
        )
    })
    .unwrap();
    assert_eq!(session("fresh-ui.html").as_deref(), Some("session-b"));
}

#[test]
fn recreating_a_board_under_a_stale_placement_claims_it_for_the_new_thread() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    // Boards deleted outside Design leave their old thread's placements behind.
    let stale = json!({"boards": {
        "stale.html": {"x": 10, "y": 20, "sessionId": "thread-old"},
        "stale-ui.html": {"x": 30, "y": 40, "sessionId": "thread-old"}
    }});
    fs::write(dir.join("canvas.json"), stale.to_string()).unwrap();
    let session = |board: &str| canvas_read(&t.0).unwrap().boards[board].session_id.clone();
    assert!(!dir.join("stale.html").exists());

    let saved = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"stale","html":"<p/>"}),
        Some("thread-new"),
    )
    .unwrap();
    assert_eq!(saved["saved"]["placement"]["sessionId"], "thread-new");
    assert_eq!(session("stale.html").as_deref(), Some("thread-new"));

    // A threadless agent write over a stale placement clears the old thread.
    let mut canvas: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("canvas.json")).unwrap()).unwrap();
    canvas["boards"]["stale-agent.html"] = json!({"x": 50, "y": 60, "sessionId": "thread-old"});
    fs::write(dir.join("canvas.json"), canvas.to_string()).unwrap();
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"stale-agent","html":"<p/>"}),
        None,
    )
    .unwrap();
    assert_eq!(session("stale-agent.html"), None);

    let saved = with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(
            &t.0,
            "stale-ui",
            "<p/>",
            None,
            None,
            Some(true),
            None,
            Some("thread-new"),
        )
    })
    .unwrap();
    assert_eq!(
        saved.placement.unwrap().session_id.as_deref(),
        Some("thread-new")
    );
    assert_eq!(session("stale-ui.html").as_deref(), Some("thread-new"));

    // The Studio writes without a thread: recreating a board over a stale
    // placement clears the old thread instead of keeping it.
    fs::remove_file(dir.join("stale-ui.html")).unwrap();
    let mut canvas: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("canvas.json")).unwrap()).unwrap();
    canvas["boards"]["stale-ui.html"]["sessionId"] = json!("thread-old");
    fs::write(dir.join("canvas.json"), canvas.to_string()).unwrap();
    assert_eq!(session("stale-ui.html").as_deref(), Some("thread-old"));
    let saved = with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(&t.0, "stale-ui", "<p/>", None, None, Some(true), None, None)
    })
    .unwrap();
    assert_eq!(saved.placement.unwrap().session_id, None);
    assert_eq!(session("stale-ui.html"), None);

    // Once the board exists it belongs to the thread that recreated it: another thread
    // is refused, blind or with the revision it inspected, and the owner is kept.
    let foreign = foreign_board_error("stale.html", Some("stale-2.html"));
    let blind = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"stale","html":"<p>v2</p>"}),
        Some("thread-other"),
    );
    assert_eq!(blind.unwrap_err(), foreign);
    let modified = list_unlocked(&t.0)
        .unwrap()
        .into_iter()
        .find(|board| board.name == "stale.html")
        .unwrap()
        .modified;
    let informed = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"stale","html":"<p>v2</p>","expected_modified":modified}),
        Some("thread-other"),
    );
    assert_eq!(informed.unwrap_err(), foreign);
    assert_eq!(read(&t.0, "stale.html").unwrap(), "<p/>");
    assert_eq!(session("stale.html").as_deref(), Some("thread-new"));
}

#[test]
fn thread_patches_refuse_blind_edits_of_another_threads_board() {
    let t = checkout();
    let original = "<style>h1{color:red}</style><h1 id=\"title\">Old</h1>";
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"landing","html":original}),
        Some("thread-a"),
    )
    .unwrap();
    let patch = |operation: &Value, expected: Option<u64>, thread: Option<&str>| {
        let mut args = json!({"name":"landing","operations":[operation]});
        if let Some(expected) = expected {
            args["expected_modified"] = json!(expected);
        }
        tool_for_session(&t.0, "pandacode_design_patch", &args, thread)
    };
    let operations = [
        json!({"action":"replace","find":"Old","value":"New"}),
        json!({"action":"set_text","selector":"#title","value":"New"}),
        json!({"action":"set_style","selector":"#title","value":"color: blue"}),
        json!({"action":"append_css","value":"h1{margin:0}"}),
    ];
    // Another thread and a thread-less caller are refused as foreign, with or without
    // the current revision.
    let foreign = foreign_board_error("landing.html", Some("landing-2.html"));
    let current = read_snapshot(&t.0, "landing.html").unwrap().modified;
    for operation in &operations {
        for thread in [Some("thread-b"), None] {
            for expected in [None, Some(current)] {
                let error = patch(operation, expected, thread).unwrap_err();
                assert_eq!(error, foreign, "{operation} {thread:?}");
            }
        }
    }
    assert_eq!(read(&t.0, "landing.html").unwrap(), original);
    // The owning thread still needs the revision.
    let error = patch(&operations[0], None, Some("thread-a")).unwrap_err();
    assert!(error.contains("already exists"), "{error}");
    // With the current revision, each of the owner's operations lands and the owner is kept.
    for operation in &operations {
        let modified = read_snapshot(&t.0, "landing.html").unwrap().modified;
        let saved = patch(operation, Some(modified), Some("thread-a")).unwrap();
        assert!(saved["saved"]["modified"].is_u64(), "{operation}: {saved}");
    }
    let html = read(&t.0, "landing.html").unwrap();
    assert!(
        html.contains("New") && html.contains("color:blue") && html.contains("margin:0"),
        "{html}"
    );
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["landing.html"]
            .session_id
            .as_deref(),
        Some("thread-a")
    );
}

#[test]
fn case_variant_board_names_cannot_bypass_thread_ownership() {
    let t = checkout();
    let run =
        |tool: &str, args: Value, thread: Option<&str>| tool_for_session(&t.0, tool, &args, thread);
    let keys = || -> Vec<String> {
        canvas_read(&t.0)
            .unwrap()
            .boards
            .into_keys()
            .filter(|key| key.eq_ignore_ascii_case("home.html"))
            .collect()
    };
    run(
        "pandacode_design_write",
        json!({"name":"home","html":"<h1 id=\"t\">A</h1>"}),
        Some("thread-a"),
    )
    .unwrap();
    // Each alias resolves to the stored board, which another thread may not change.
    let foreign = foreign_board_error("home.html", Some("home-2.html"));
    for name in ["Home", "HOME.html", "hOmE"] {
        let error = run(
            "pandacode_design_write",
            json!({"name":name,"html":"<p>B</p>"}),
            Some("thread-b"),
        )
        .unwrap_err();
        assert_eq!(error, foreign, "{name}");
        let error = run(
            "pandacode_design_patch",
            json!({"name":name,"operations":[{"action":"replace","find":"A","value":"B"}]}),
            Some("thread-b"),
        )
        .unwrap_err();
        assert_eq!(error, foreign, "{name}");
    }
    assert_eq!(read(&t.0, "home.html").unwrap(), "<h1 id=\"t\">A</h1>");
    assert_eq!(keys(), ["home.html"]);

    // The owner can use an alias. A revision-checked patch uses the stored filename.
    let aliased = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"Home","html":"<h1 id=\"t\">A2</h1>","group":"G"}),
        Some("thread-a"),
    );
    assert!(aliased.unwrap_err().contains("stored as 'home.html'"));
    let saved = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home.html","html":"<h1 id=\"t\">A2</h1>","group":"G"}),
        Some("thread-a"),
    )
    .unwrap();
    assert_eq!(saved["saved"]["name"], "home.html");
    let modified = saved["saved"]["modified"].as_u64().unwrap();
    let patched = run(
        "pandacode_design_patch",
        json!({"name":"home.html","expected_modified":modified,
            "operations":[{"action":"set_text","selector":"#t","value":"B"}]}),
        Some("thread-a"),
    )
    .unwrap();
    assert_eq!(patched["saved"]["name"], "home.html");
    let names: Vec<_> = list(&t.0).unwrap().into_iter().map(|b| b.name).collect();
    assert_eq!(names, ["home.html"]);
    assert_eq!(keys(), ["home.html"]);
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(
        canvas.boards["home.html"].session_id.as_deref(),
        Some("thread-a")
    );

    // UI writes resolve the alias and placement deltas use the listed filename.
    write_ui_checked(&t.0, "Home", "<p>UI</p>", None, None, Some(true), None).unwrap();
    assert!(
        write_ui_checked(&t.0, "HOME", "<p/>", None, Some(true), None, None)
            .unwrap_err()
            .contains("already exists")
    );
    let updates = serde_json::from_value::<PlacementUpdates>(
        json!({"home.html": {"x": 7, "sessionId": "thread-b"}}),
    )
    .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    assert_eq!(keys(), ["home.html"]);
    let stored = &canvas_read(&t.0).unwrap().boards["home.html"];
    assert_eq!(
        (stored.x, stored.session_id.as_deref()),
        (7.0, Some("thread-a"))
    );
    assert_eq!(list(&t.0).unwrap().len(), 1);
}

#[test]
fn canvas_deltas_never_reassign_or_clear_board_owners() {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>"}),
        Some("thread-1"),
    )
    .unwrap();
    write(&t.0, "loose", "<p/>").unwrap();
    let updates = |value: Value| serde_json::from_value::<PlacementUpdates>(value).unwrap();
    let owner = |name: &str| canvas_read(&t.0).unwrap().boards[name].session_id.clone();
    for patch in [
        json!({"sessionId": null}),
        json!({"sessionId": "thread-2"}),
        json!({"x": 12, "sessionId": "thread-2"}),
        json!({"group": "G", "sessionId": null}),
    ] {
        canvas_save_delta(&t.0, &updates(json!({"home.html": patch}))).unwrap();
        assert_eq!(owner("home.html").as_deref(), Some("thread-1"), "{patch}");
    }
    let stored = &canvas_read(&t.0).unwrap().boards["home.html"];
    assert_eq!((stored.x, stored.group.as_deref()), (12.0, Some("G")));
    // A delta that first places an unattributed board cannot attribute it either.
    canvas_save_delta(
        &t.0,
        &updates(json!({"loose.html": {"x": 1, "y": 2, "sessionId": "thread-2"}})),
    )
    .unwrap();
    assert_eq!(owner("loose.html"), None);
}

#[test]
fn corrupt_canvas_refuses_agent_writes_over_existing_boards() {
    // Structural damage, or an owner that cannot be read, fails closed for every board.
    let corrupt: [&[u8]; 5] = [
        b"{broken",
        &[0xff],
        br#"{"boards":{"home.html":{"x":0,"y":0,"sessionId":7}}}"#,
        br#"{"version":2,"boards":{"home.html":{"x":0,"y":0}}}"#,
        br#"{"boards":[]}"#,
    ];
    for data in corrupt {
        let t = checkout();
        let modified = owned_board_under_corrupt_canvas(&t.0, data);
        for session in [Some("thread-b"), Some("thread-a"), None] {
            let error = tool_for_session(
                &t.0,
                "pandacode_design_write",
                &json!({"name":"Home","html":"<p>Blind</p>"}),
                session,
            )
            .unwrap_err();
            assert!(error.contains("Reset layout in Design Studio"), "{error}");
            assert_eq!(read(&t.0, "home").unwrap(), "<p id=\"t\">Owner</p>");
            assert_eq!(fs::read(t.0.join(DIR).join("canvas.json")).unwrap(), data);
        }
        // A new board is still writable, with the canvas warning surfaced.
        let fresh = tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"fresh","html":"<p>New</p>"}),
            Some("thread-b"),
        )
        .unwrap();
        assert!(fresh["warning"].as_str().unwrap().contains("canvas.json"));
        // A matching revision still cannot establish ownership.
        let error = tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home","html":"<p>Seen</p>","expected_modified":modified}),
            Some("thread-b"),
        )
        .unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
        assert_eq!(read(&t.0, "home").unwrap(), "<p id=\"t\">Owner</p>");
    }
}

#[test]
fn corrupt_canvas_refuses_agent_patches_over_existing_boards() {
    let t = checkout();
    let modified = owned_board_under_corrupt_canvas(&t.0, b"{broken");
    let patch =
        |args: Value, session| tool_for_session(&t.0, "pandacode_design_patch", &args, session);
    let ops = json!([{"action":"set_text","selector":"#t","value":"Patched"}]);
    for session in [Some("thread-b"), Some("thread-a"), None] {
        let error = patch(json!({"name":"home","operations":ops}), session).unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
        assert_eq!(read(&t.0, "home").unwrap(), "<p id=\"t\">Owner</p>");
    }
    let error = patch(
        json!({"name":"home","operations":ops,"expected_modified":modified}),
        Some("thread-b"),
    )
    .unwrap_err();
    assert!(error.contains("Reset layout in Design Studio"), "{error}");
    assert_eq!(read(&t.0, "home").unwrap(), "<p id=\"t\">Owner</p>");
    // With a healthy canvas a patch reports no warning.
    let t = checkout();
    write(&t.0, "home", "<p id=\"t\">Old</p>").unwrap();
    let result = tool_current(
        &t.0,
        "pandacode_design_patch",
        &json!({"name":"home","operations":ops}),
    )
    .unwrap();
    assert!(result["warning"].is_null(), "{result}");
}

#[test]
fn case_variant_writes_and_patches_report_the_stored_board_name() {
    let root = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root.0).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "auto")
        .unwrap();
    let checkout = || task_root_from(&store, &task.id, true).unwrap();
    run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p id=\"t\">Home</p>"}),
    )
    .unwrap();
    let expected = json!({"projectId": project.id, "sessionId": task.id, "board": "home.html", "kind": "board"});
    let revision = list(&root.0).unwrap()[0].modified;
    // A blind alias write names the stored board; a revision belongs to that spelling.
    let blind = run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_write",
        &json!({"name":"Home","html":"<p id=\"t\">Again</p>"}),
    );
    assert_eq!(
        blind.unwrap_err(),
        blind_overwrite_error("home.html", revision)
    );
    let aliased = run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_write",
        &json!({"name":"Home","html":"<p id=\"t\">Again</p>","expected_modified":revision}),
    );
    assert!(aliased.unwrap_err().contains("stored as 'home.html'"));
    let (written, payload) = run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_write",
        &json!({"name":"home.html","html":"<p id=\"t\">Again</p>","expected_modified":revision}),
    )
    .unwrap();
    assert_eq!(written["saved"]["name"], "home.html");
    assert_eq!(payload, expected);
    let revision = written["saved"]["modified"].clone();
    let (patched, payload) = run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_patch",
        &json!({"name":"home","operations":[{"action":"set_text","selector":"#t","value":"Patched"}],"expected_modified":revision}),
    )
    .unwrap();
    assert_eq!(patched["saved"]["name"], "home.html");
    assert_eq!(payload, expected);
    assert_eq!(
        agent_changed_payload(
            &project.id,
            &task.id,
            "pandacode_design_patch",
            &json!({"name":"Home"}),
            &patched
        ),
        expected
    );
}

#[test]
fn corrupt_canvas_survives_a_new_board_write_so_blind_writes_stay_refused() {
    let t = checkout();
    let corrupt = b"<<<<<<< ours\n{\"boards\":{}}\n=======\n>>>>>>> theirs\n";
    let modified = owned_board_under_corrupt_canvas(&t.0, corrupt);
    let canvas_path = t.0.join(DIR).join("canvas.json");
    let backup_path = t.0.join(DIR).join(CANVAS_BACKUP);
    // Thread B may still create its own board; canvas.json is left exactly as it was.
    let fresh = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"fresh","html":"<p>New</p>","group":"B"}),
        Some("thread-b"),
    )
    .unwrap();
    let warning = fresh["warning"].as_str().unwrap();
    assert!(warning.contains("left unchanged"), "{warning}");
    assert!(fresh["saved"]["placement"].is_null(), "{fresh}");
    assert_eq!(read(&t.0, "fresh").unwrap(), "<p>New</p>");
    assert_eq!(fs::read(&canvas_path).unwrap(), corrupt);
    assert!(!backup_path.exists());
    // So thread B's next blind write over thread A's board is still refused.
    for name in ["home", "Home"] {
        let error = tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":name,"html":"<p>Blind</p>"}),
            Some("thread-b"),
        )
        .unwrap_err();
        assert!(error.contains("Reset layout in Design Studio"), "{error}");
        assert_eq!(read(&t.0, "home").unwrap(), "<p id=\"t\">Owner</p>");
    }
    // A Studio placement of a new board saves it unplaced, keeping the canvas too.
    let ui = write_ui_checked(&t.0, "studio", "<p>UI</p>", None, None, Some(true), None).unwrap();
    assert!(ui.placement.is_none());
    assert_eq!(fs::read(&canvas_path).unwrap(), corrupt);
    // Even a revisioned write must wait for layout repair.
    let error = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Seen</p>","expected_modified":modified}),
        Some("thread-b"),
    )
    .unwrap_err();
    assert!(error.contains("Reset layout in Design Studio"), "{error}");
    assert_eq!(read(&t.0, "home").unwrap(), "<p id=\"t\">Owner</p>");
    assert_eq!(fs::read(&canvas_path).unwrap(), corrupt);
    assert!(!backup_path.exists());
    // Reset layout (a full save) is the recovery: the damaged bytes are backed up first.
    let reset = |root: &Path| {
        let damaged = canvas_read(root).unwrap();
        assert!(damaged.corrupt);
        with_checkout_lock(root, || {
            canvas_save_checked(root, &CanvasState::default(), damaged.modified)
        })
        .unwrap()
        .warning
        .unwrap()
    };
    let warning = reset(&t.0);
    assert!(
        warning.contains(&format!("{DIR}/{CANVAS_BACKUP}")),
        "{warning}"
    );
    assert_eq!(fs::read(&backup_path).unwrap(), corrupt);
    assert!(!canvas_read(&t.0).unwrap().corrupt);
    // A later recovery keeps that first backup.
    fs::write(&canvas_path, b"{second").unwrap();
    assert!(reset(&t.0).contains("earlier backup"));
    assert_eq!(fs::read(&backup_path).unwrap(), corrupt);
}

#[test]
fn null_delta_keeps_the_owner_of_a_board_still_on_disk() {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>"}),
        Some("thread-a"),
    )
    .unwrap();
    write_ui_checked(&t.0, "loose", "<p/>", None, None, Some(true), None).unwrap();
    let updates = |value: Value| serde_json::from_value::<PlacementUpdates>(value).unwrap();
    canvas_save_delta(
        &t.0,
        &updates(json!({"home.html": null, "loose.html": null})),
    )
    .unwrap();
    let boards = canvas_read(&t.0).unwrap().boards;
    assert_eq!(boards["home.html"].session_id.as_deref(), Some("thread-a"));
    // An unowned placement is still cleared.
    assert!(!boards.contains_key("loose.html"));
    // Once the file is gone the owned placement is stale and a null removes it.
    fs::remove_file(t.0.join(DIR).join("home.html")).unwrap();
    canvas_save_delta(&t.0, &updates(json!({"home.html": null}))).unwrap();
    assert!(!canvas_read(&t.0).unwrap().boards.contains_key("home.html"));
}

#[test]
fn case_variant_reads_resolve_the_stored_board_name() {
    let t = checkout();
    write(&t.0, "home", "<main style=\"color:#123456\">Home</main>").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    // Resolution reads the directory listing, so it names `home.html` even where the
    // filesystem would open `HOME.html` itself, and it would find it where it would not.
    for requested in ["home", "HOME", "Home.html", "hOmE.html"] {
        assert_eq!(resolve_board_name(&dir, requested).unwrap(), "home.html");
        let snapshot = read_snapshot(&t.0, requested).unwrap();
        assert_eq!(snapshot.name, "home.html");
        assert!(snapshot.html.contains("Home"));
        if requested.ends_with(".html") {
            assert!(preview_snapshot(&t.0, requested).is_err());
        } else {
            assert!(preview_snapshot(&t.0, requested)
                .unwrap()
                .html
                .contains("Home"));
        }
        for mode in ["audit", "tree", "html"] {
            let inspected = tool(
                &t.0,
                "pandacode_design_inspect",
                &json!({"name": requested, "mode": mode}),
            )
            .unwrap();
            assert_eq!(inspected["artboard"], "home.html", "{mode}: {inspected}");
        }
        let report =
            with_checkout_lock(&t.0, || design_audit_unlocked(&t.0, requested, Some(false)))
                .unwrap();
        assert_eq!(report.artboard, "home.html");
        assert_eq!(report.hardcoded_colors, ["#123456"]);
    }
    assert_eq!(resolve_board_name_in(&t.0, "Home").unwrap(), "home.html");
    assert_eq!(resolve_board_name(&dir, "missing").unwrap(), "missing.html");
    assert!(read_snapshot(&t.0, "missing")
        .unwrap_err()
        .contains("No artboard named missing.html"));
    assert!(resolve_board_name(&dir, "../x").is_err());
}

#[test]
fn full_canvas_saves_ignore_client_session_ids_and_keep_stored_owners() {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>"}),
        Some("thread-1"),
    )
    .unwrap();
    write_ui_checked(&t.0, "loose", "<p/>", None, None, Some(true), None).unwrap();
    let owner = |name: &str| canvas_read(&t.0).unwrap().boards[name].session_id.clone();
    let save = |boards: Value| {
        let mut canvas: CanvasState = serde_json::from_value(json!({ "boards": boards })).unwrap();
        canvas.modified = canvas_read(&t.0).unwrap().modified;
        with_checkout_lock(&t.0, || canvas_save_checked(&t.0, &canvas, canvas.modified)).unwrap()
    };
    // Reassigning, clearing or claiming ownership through a full save is ignored.
    save(json!({
        "home.html": {"x": 5, "y": 6, "sessionId": "thread-2"},
        "loose.html": {"x": 7, "y": 8, "sessionId": "thread-2"}
    }));
    assert_eq!(owner("home.html").as_deref(), Some("thread-1"));
    assert_eq!(owner("loose.html"), None);
    assert_eq!(canvas_read(&t.0).unwrap().boards["home.html"].x, 5.0);
    save(json!({"home.html": {"x": 9, "y": 9}, "loose.html": {"x": 7, "y": 8}}));
    assert_eq!(owner("home.html").as_deref(), Some("thread-1"));
    // A payload that omits an owned board still on disk keeps its stored placement.
    save(json!({"loose.html": {"x": 1, "y": 1, "sessionId": "thread-2"}}));
    let boards = canvas_read(&t.0).unwrap().boards;
    assert_eq!(boards["home.html"].session_id.as_deref(), Some("thread-1"));
    assert_eq!(boards["home.html"].x, 9.0);
    assert_eq!(boards["loose.html"].session_id, None);
    // An unowned placement the payload omits is dropped, as before.
    save(json!({}));
    let boards = canvas_read(&t.0).unwrap().boards;
    assert!(boards.contains_key("home.html") && !boards.contains_key("loose.html"));
}

#[test]
fn inspect_reports_the_revision_that_unlocks_an_unowned_board_write() {
    let t = checkout();
    // A board no thread owns (made outside a thread) stays writable by any thread that
    // passes the revision it inspected.
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p id=\"t\">One</p>"}),
    )
    .unwrap();
    let blind = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Blind</p>"}),
        Some("thread-2"),
    )
    .unwrap_err();
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    let mut revision = listed["artboards"][0]["modified"].as_u64().unwrap();
    assert_eq!(blind, blind_overwrite_error("home.html", revision));
    for (index, mode) in ["audit", "tree", "html"].into_iter().enumerate() {
        let inspected = tool_for_session(
            &t.0,
            "pandacode_design_inspect",
            &json!({"name":"Home","mode":mode}),
            Some("thread-2"),
        )
        .unwrap();
        assert_eq!(inspected["modified"].as_u64(), Some(revision), "{mode}");
        let html = format!("<p id=\"t\">Edit {index}</p>");
        let saved = tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home","html":html,"expected_modified":inspected["modified"]}),
            Some("thread-2"),
        )
        .unwrap();
        assert_eq!(read(&t.0, "home").unwrap(), html);
        revision = saved["saved"]["modified"].as_u64().unwrap();
    }
    // The default mode reports it too, and a patch accepts it.
    let inspected = tool(&t.0, "pandacode_design_inspect", &json!({"name":"home"})).unwrap();
    assert_eq!(inspected["modified"].as_u64(), Some(revision));
    tool_for_session(
        &t.0,
        "pandacode_design_patch",
        &json!({"name":"home","operations":[{"action":"set_text","selector":"#t","value":"P"}],
            "expected_modified":inspected["modified"]}),
        Some("thread-2"),
    )
    .unwrap();
    assert!(read(&t.0, "home").unwrap().contains(">P<"));
    // Editing an unowned board claims nothing.
    let owner = &canvas_read(&t.0).unwrap().boards["home.html"].session_id;
    assert_eq!(owner.as_deref(), None);
}

#[test]
fn design_write_never_reveals_another_threads_owner() {
    let t = checkout();
    let owner = "0b8f6c1e-3f4a-4c2d-9a7e-5d1f2b3c4d5e";
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>A</p>"}),
        Some(owner),
    )
    .unwrap();
    let expected_modified = list(&t.0).unwrap()[0].modified;
    let refused = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home.html","html":"<p>B</p>","theme":"dark","expected_modified":expected_modified}),
        Some("thread-b"),
    )
    .unwrap_err();
    assert_eq!(refused, foreign_board_error("home.html", Some("home-2.html")));
    assert!(!refused.contains(owner), "{refused}");
    // The list shows the board as another thread's, without its id.
    let listed = tool_for_session(&t.0, "pandacode_design_list", &json!({}), Some("thread-b"))
        .unwrap();
    assert_eq!(listed["canvas"]["boards"]["home.html"]["sessionId"], "other");
    assert!(!listed.to_string().contains(owner), "{listed}");
    // The stored owner and placement are unchanged, and the owner still sees its own id.
    let stored = canvas_read(&t.0).unwrap();
    assert_eq!(
        stored.boards["home.html"].session_id.as_deref(),
        Some(owner)
    );
    assert_eq!(stored.boards["home.html"].theme, None);
    assert_eq!(read(&t.0, "home").unwrap(), "<p>A</p>");
    let saved = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>C</p>","group":"g"}),
        Some(owner),
    )
    .unwrap();
    assert_eq!(saved["saved"]["placement"]["sessionId"], owner);
}

#[test]
fn delete_removes_case_variant_placements() {
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    write(&t.0, "keep", "<p/>").unwrap();
    fs::write(
        t.0.join(DIR).join("canvas.json"),
        r#"{"boards":{"home.html":{"x":0,"y":0},"HOME.html":{"x":1,"y":1},"keep.html":{"x":2,"y":2}}}"#,
    )
    .unwrap();
    delete(&t.0, "home").unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.keys().collect::<Vec<_>>(), vec!["keep.html"]);
}

#[test]
fn case_only_rename_preserves_owner_in_placement_delta() {
    let t = case_renamed_owned_artboard();
    let updates = serde_json::from_value(json!({
        "Home.html": {"width": 390, "expected": {"sessionId": "owner"}}
    }))
    .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    assert_case_renamed_owner(&t.0);
}

#[test]
fn mixed_placement_delta_preserves_the_owner_after_a_case_only_rename() {
    let t = case_renamed_owned_artboard();
    write(&t.0, "away.html", "<p>Away</p>").unwrap();
    let before = canvas_read(&t.0).unwrap().boards["home.html"].clone();
    let updates = serde_json::from_value(json!({
        "home.html": {"x": 900},
        "away.html": {"x": 42},
    })).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let saved = canvas_read(&t.0).unwrap();
    assert_eq!(saved.boards["Home.html"], before);
    assert!(!saved.boards.contains_key("home.html"));
    assert_eq!(saved.boards["away.html"].x, 42.0);
    let err = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"Home.html", "html":"<p>Overwrite</p>"}),
        Some("other"),
    ).unwrap_err();
    assert!(err.contains("another thread"), "{err}");
}

#[test]
fn case_only_rename_preserves_owner_when_allocating_another_board() {
    let t = case_renamed_owned_artboard();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"second", "html":"<p>Second</p>"}),
        Some("another-thread"),
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.len(), 2);
    assert!(!canvas.boards.contains_key("home.html"));
    assert_eq!(
        canvas.boards["Home.html"].session_id.as_deref(),
        Some("owner")
    );
    assert_eq!(
        canvas.boards["second.html"].session_id.as_deref(),
        Some("another-thread")
    );
}

#[test]
fn case_only_rename_preserves_owner_when_agent_updates_metadata() {
    let t = case_renamed_owned_artboard();
    let dir = t.0.join(DIR);
    // Reproduce an ownerless exact placement left by an older writer.
    let path = dir.join("canvas.json");
    let mut stored: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    stored["boards"]["Home.html"] = json!({"x":900, "y":900});
    fs::write(&path, stored.to_string()).unwrap();
    let revision = read_snapshot(&t.0, "Home.html").unwrap().modified;
    let args = json!({"name":"Home.html", "html":"<p>Updated</p>", "group":"Revised", "width":390,
        "theme":"dark", "expected_modified":revision});
    for (tool, args) in [
        ("pandacode_design_write", args.clone()),
        ("pandacode_design_patch", json!({
            "name":"Home.html", "expected_modified":revision,
            "operations":[{"action":"append_css","value":"p {color: red}"}]
        })),
    ] {
        let error = tool_for_session(&t.0, tool, &args, Some("another-thread")).unwrap_err();
        assert!(error.contains("belongs to another thread"), "{error}");
    }
    assert_eq!(read_snapshot(&t.0, "Home.html").unwrap().modified, revision);
    tool_for_session(&t.0, "pandacode_design_write", &args, Some("owner")).unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.len(), 1);
    let placement = &canvas.boards["Home.html"];
    assert_eq!(placement.session_id.as_deref(), Some("owner"));
    assert_eq!(placement.x, 0.0);
    assert_eq!(placement.group.as_deref(), Some("Revised"));
    assert_eq!(placement.width, Some(390.0));
    assert_eq!(placement.theme, Some(BoardTheme::Dark));
}

#[test]
fn case_only_rename_preserves_owner_on_studio_placed_write() {
    let t = case_renamed_owned_artboard();
    write_ui_checked(
        &t.0,
        "Home.html",
        "<p>Updated</p>",
        None,
        None,
        Some(true),
        None,
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.len(), 1);
    assert_eq!(
        canvas.boards["Home.html"].session_id.as_deref(),
        Some("owner")
    );
    assert_eq!(canvas.boards["Home.html"].group.as_deref(), Some("Screens"));
}

#[test]
fn case_only_rename_preserves_owner_in_full_canvas_save() {
    let t = case_renamed_owned_artboard();
    let mut canvas = canvas_read(&t.0).unwrap();
    let mut placement = canvas.boards.remove("home.html").unwrap();
    placement.width = Some(390.0);
    placement.session_id = Some("ignored-client-owner".into());
    canvas.boards.insert("Home.html".into(), placement);
    canvas_save(&t.0, &canvas).unwrap();
    assert_case_renamed_owner(&t.0);
}

#[test]
#[cfg(unix)]
fn placed_artboard_creation_publishes_owner_first_and_rolls_back_on_failure() {
    let t = checkout();
    let dir = t.0.join(DIR);
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"existing", "html":"<p>Existing</p>"}),
        Some("owner"),
    )
    .unwrap();
    let live = dir.join("canvas.json");
    let before = fs::read(&live).unwrap();
    let modified = fs::metadata(&live).unwrap().modified().unwrap();
    for (via_studio, fail_after_publish) in [(false, false), (false, true), (true, true)] {
        let observed = dir.clone();
        let result = with_atomic_write_hook(
            Box::new(move |name, published| {
                if name == "new.html" {
                    let raw = fs::read(observed.join("canvas.json")).unwrap();
                    let canvas: Value = serde_json::from_slice(&raw).unwrap();
                    assert_eq!(canvas["boards"]["new.html"]["sessionId"], "new-owner");
                    assert_eq!(observed.join("new.html").exists(), published);
                    if published == fail_after_publish {
                        return Err("Injected artboard write failure".into());
                    }
                }
                Ok(())
            }),
            || {
                if via_studio {
                    with_checkout_lock(&t.0, || {
                        write_ui_checked_unlocked(
                            &t.0,
                            "new",
                            "<p>New</p>",
                            None,
                            Some(true),
                            Some(true),
                            None,
                            Some("new-owner"),
                        )
                    })
                    .map(drop)
                } else {
                    tool_for_session(
                        &t.0,
                        "pandacode_design_write",
                        &json!({"name":"new", "html":"<p>New</p>"}),
                        Some("new-owner"),
                    )
                    .map(drop)
                }
            },
        );
        assert_eq!(result.unwrap_err(), "Injected artboard write failure");
        assert!(!dir.join("new.html").exists());
        assert_eq!(fs::read(&live).unwrap(), before);
        assert_eq!(fs::metadata(&live).unwrap().modified().unwrap(), modified);
    }
}

#[test]
fn creates_and_claims_a_board_after_a_placement_only_interruption() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("canvas.json"),
        br#"{"boards":{"home.html":{"x":10,"y":20,"width":390,"sessionId":"interrupted"}}}"#,
    )
    .unwrap();
    assert!(list(&t.0).unwrap().is_empty());
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Retry</p>"}),
        Some("retry"),
    )
    .unwrap();
    assert_eq!(read(&t.0, "home").unwrap(), "<p>Retry</p>");
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(
        canvas.boards["home.html"].session_id.as_deref(),
        Some("retry")
    );
    assert_eq!(canvas.boards["home.html"].width, None);
}

#[test]
fn canvas_save_checked_holds_os_lock_from_absent_dir_and_preserves_cas_and_owners() {
    let t = checkout();
    // Compute the checkout's recovery lock path while leaving `.pandacode/design/` absent.
    let lock_path = {
        let dir = design_dir(&t.0, true).unwrap().unwrap();
        let path = dir.recovery_lock_path().unwrap();
        fs::remove_dir_all(t.0.join(".pandacode")).unwrap();
        path
    };
    assert!(!t.0.join(DIR).exists());

    // Another process holding the OS lock blocks `canvas_save_checked` even when `.pandacode/design/`
    // starts absent, so CAS cannot be checked unlocked before the directory exists.
    let external_lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    external_lock.try_lock().unwrap();
    let blocked = with_checkout_lock(&t.0, || {
        canvas_save_checked(&t.0, &CanvasState::default(), Some(0))
    });
    assert!(blocked.is_err());

    // Simulate another writer creating an owned board while holding the lock, then releasing it.
    drop(external_lock);
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home", "html": "<p>Owned</p>"}),
        Some("owner-thread"),
    )
    .unwrap();
    // Stale CAS (`Some(0)`) from before `.pandacode/design/` existed cannot overwrite or wipe owners.
    let conflict = with_checkout_lock(&t.0, || {
        canvas_save_checked(&t.0, &CanvasState::default(), Some(0))
    });
    assert!(conflict
        .unwrap_err()
        .contains("Canvas changed since you last read it"));
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home.html"]
            .session_id
            .as_deref(),
        Some("owner-thread")
    );

    #[cfg(unix)]
    {
        // From an absent `.pandacode/design/`, the OS recovery lock is held continuously
        // through the atomic write of `canvas.json`.
        let fresh = checkout();
        assert!(!fresh.0.join(DIR).exists());
        let root = fresh.0.clone();
        with_atomic_write_hook(
            Box::new(move |name, published| {
                if name == "canvas.json" && !published {
                    let other = design_dir(&root, false)?.unwrap();
                    assert!(other.lock_recovery_state().is_err());
                }
                Ok(())
            }),
            || {
                with_checkout_lock(&fresh.0, || {
                    canvas_save_checked(&fresh.0, &CanvasState::default(), Some(0))
                })
            },
        )
        .unwrap();
    }
}

#[test]
fn stale_foreign_case_variant_placement_does_not_block_owned_live_board() {
    let t = checkout();
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home.html", "html": "<p>Owned by B</p>"}),
        Some("thread-b"),
    )
    .unwrap();
    let canvas_path = t.0.join(DIR).join("canvas.json");
    let mut stored: Value = serde_json::from_slice(&fs::read(&canvas_path).unwrap()).unwrap();
    // Inject a stale foreign placement `"Home.html"` that sorts before `"home.html"`.
    stored["boards"]["Home.html"] = json!({"x": 500, "y": 0, "sessionId": "thread-a"});
    fs::write(&canvas_path, stored.to_string()).unwrap();

    // Thread B can write and patch its live `home.html` with the revision.
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home.html", "html": "<p>Updated by B</p>"}),
        Some("thread-b"),
    )
    .unwrap();
    tool_current_for(
        &t.0,
        "pandacode_design_patch",
        &json!({
            "name": "home.html",
            "operations": [{"action": "replace", "find": "Updated by B", "value": "Patched by B"}]
        }),
        Some("thread-b"),
    )
    .unwrap();
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>Patched by B</p>");

    // Nobody can blind-write or blind-patch the live `home.html`.
    let write_err = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home.html", "html": "<p>Hijack</p>"}),
        Some("thread-a"),
    )
    .unwrap_err();
    assert!(write_err.contains("Artboard 'home.html'"), "{write_err}");
    let patch_err = tool_for_session(
        &t.0,
        "pandacode_design_patch",
        &json!({
            "name": "home.html",
            "operations": [{"action": "replace", "find": "Patched by B", "value": "Hijack"}]
        }),
        Some("thread-a"),
    )
    .unwrap_err();
    assert!(patch_err.contains("Artboard 'home.html'"), "{patch_err}");

    // Metadata write by Thread B also succeeds and keeps Thread B's ownership.
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home.html", "html": "<p>Grouped by B</p>", "group": "Main"}),
        Some("thread-b"),
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(
        canvas.boards["home.html"].session_id.as_deref(),
        Some("thread-b")
    );
    assert_eq!(canvas.boards["home.html"].group.as_deref(), Some("Main"));
    assert!(!canvas.boards.contains_key("Home.html"));
}

#[test]
fn worktree_replacement_from_a_foreign_repository_cannot_resolve_or_merge() {
    let project = checkout();
    let foreign = checkout();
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
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    for root in [&project.0, &foreign.0] {
        git(root, &["init", "-b", "main"]);
        git(root, &["commit", "--allow-empty", "-m", "Base"]);
    }
    let linked_path = git_fixture_path(&linked.0).to_str().unwrap();
    git(
        &project.0,
        &["worktree", "add", "-b", "feature", linked_path],
    );
    git(&linked.0, &["commit", "--allow-empty", "-m", "Feature"]);
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let registered = store.add_project(&project.0).unwrap();
    let task = store
        .create_session(&registered.id, "codex", "default", "ask")
        .unwrap();
    store
        .attach_worktree(&task.id, &linked.0, "feature")
        .unwrap();
    let route = StoredCheckout::from_store(&store, &registered.id, Some(&task.id)).unwrap();
    assert_eq!(route.resolve().unwrap(), linked.0);
    let previous_token = checkout_token(&linked.0).unwrap();

    git(&project.0, &["worktree", "remove", linked_path]);
    git(
        &foreign.0,
        &["worktree", "add", "-b", "feature", linked_path],
    );
    assert_ne!(checkout_token(&linked.0).unwrap(), previous_token);
    assert!(route.resolve().is_err());
    let before = git(&project.0, &["rev-parse", "HEAD"]);
    let store = Arc::new(Mutex::new(store));
    assert_eq!(
        crate::merge_task_worktree(&store, &task.id, crate::workspace::Trust::Desktop).unwrap_err(),
        CHECKOUT_CHANGED,
    );
    assert_eq!(git(&project.0, &["rev-parse", "HEAD"]), before);
}

#[test]
fn agents_cannot_change_another_threads_board_but_owners_studio_and_unowned_boards_can() {
    let t = checkout();
    let write = |name: &str, html: &str, thread: Option<&str>| {
        tool_current_for(
            &t.0,
            "pandacode_design_write",
            &json!({"name": name, "html": html}),
            thread,
        )
    };
    let patch = |name: &str, find: &str, value: &str, thread: Option<&str>| {
        tool_current_for(
            &t.0,
            "pandacode_design_patch",
            &json!({"name": name, "operations": [{"action":"replace","find":find,"value":value}]}),
            thread,
        )
    };
    write("home", "<p>A</p>", Some("thread-a")).unwrap();
    // A Studio board takes `home-2.html`, so the suggestion skips it.
    write_ui_checked(&t.0, "home-2", "<p>Studio</p>", None, None, Some(true), None).unwrap();

    // Thread B, holding the current revision, is refused for both writes and patches and
    // told a free name; the board and its owner are untouched.
    let foreign = foreign_board_error("home.html", Some("home-3.html"));
    assert!(foreign.contains("home-3.html") && foreign.contains("ask the user"), "{foreign}");
    assert_eq!(write("home", "<p>B</p>", Some("thread-b")).unwrap_err(), foreign);
    assert_eq!(patch("home", "A", "B", Some("thread-b")).unwrap_err(), foreign);
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>A</p>");

    // Following the suggestion works, and the new board is thread B's.
    let saved = write("home-3", "<p>B</p>", Some("thread-b")).unwrap();
    assert_eq!(saved["saved"]["placement"]["sessionId"], "thread-b");
    // Now thread A is the foreign one on thread B's board.
    assert_eq!(
        patch("home-3", "B", "A", Some("thread-a")).unwrap_err(),
        foreign_board_error("home-3.html", Some("home-3-2.html"))
    );

    // The owner keeps writing and patching its board.
    write("home", "<p>A2</p>", Some("thread-a")).unwrap();
    patch("home", "A2", "A3", Some("thread-a")).unwrap();
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>A3</p>");

    // A board no thread owns stays open to every thread, and claims nothing.
    patch("home-2", "Studio", "B", Some("thread-b")).unwrap();
    write("home-2", "<p>A</p>", Some("thread-a")).unwrap();
    assert_eq!(read(&t.0, "home-2.html").unwrap(), "<p>A</p>");
    assert_eq!(canvas_read(&t.0).unwrap().boards["home-2.html"].session_id, None);

    // The Studio (the user) keeps full access to a thread's board, and its owner is kept.
    let modified = read_snapshot(&t.0, "home.html").unwrap().modified;
    write_ui_checked(&t.0, "home", "<p>User</p>", Some(modified), None, Some(true), None)
        .unwrap();
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>User</p>");
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home.html"].session_id.as_deref(),
        Some("thread-a")
    );
}

#[test]
fn foreign_board_suggestions_stay_valid_names() {
    let t = checkout();
    let long = "a".repeat(64);
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name": long, "html": "<p/>"}),
        Some("thread-a"),
    )
    .unwrap();
    let error = tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name": long, "html": "<p/>"}),
        Some("thread-b"),
    )
    .unwrap_err();
    let suggestion = format!("{}-2.html", "a".repeat(62));
    assert_eq!(artboard_name(&suggestion).unwrap(), suggestion);
    assert_eq!(
        error,
        foreign_board_error(&format!("{long}.html"), Some(&suggestion))
    );
    // Without a suggestion the message still says what to do.
    let bare = foreign_board_error("home.html", None);
    assert!(bare.contains("under a new name") && bare.contains("ask the user"), "{bare}");
}
