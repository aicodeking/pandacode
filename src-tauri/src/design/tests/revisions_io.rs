//! Revisioned reads and writes: CAS, JSON snapshots, bounded reads, publication and round 8-9 deletes.
use super::*;

#[test]
fn round20_artboard_cas_detects_same_length_edits_with_restored_mtime() {
    let t = checkout();
    let before = write(&t.0, "home", "<p>Before</p>").unwrap();
    replace_preserving_mtime(&t.0.join(DIR).join("home.html"), "Before", "Edited");
    let after = preview_snapshot(&t.0, "home").unwrap().artboard_modified;
    assert_ne!(before.modified, after);
    assert_eq!(list(&t.0).unwrap()[0].modified, after);
    assert!(write_ui(&t.0, "home", "Stale", Some(before.modified))
        .unwrap_err()
        .contains("conflict"));
}


#[test]
fn round20_duplicate_reserves_tall_rows_and_inherits_source_metadata() {
    let t = checkout();
    let html = r#"<meta name="artboard-width" content="400">"#;
    for name in ["home.html", "staggered.html", "next-row.html"] {
        write(&t.0, name, html).unwrap();
    }
    let updates = serde_json::from_value(json!({
        "home.html": {"width": 600, "group": "Screens", "theme": "dark"},
        "staggered.html": {"defaultX": 1100, "defaultY": 983},
        "next-row.html": {"defaultX": 1600, "defaultY": 984}
    }))
    .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();

    let duplicate = |name, near| {
        write_ui_checked(&t.0, name, html, None, Some(true), None, Some(near))
            .unwrap()
            .placement
            .unwrap()
    };
    let placed = duplicate("home-copy.html", "home.html");
    // The inherited width reaches the staggered board, but the next row
    // starts exactly outside the reserved height.
    assert_eq!((placed.x, placed.y), (1600.0, 0.0));
    assert_eq!(placed.width, Some(600.0));
    assert_eq!(placed.group.as_deref(), Some("Screens"));
    assert_eq!(placed.theme, Some(BoardTheme::Dark));
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["home-copy.html"].theme,
        Some(BoardTheme::Dark)
    );

    write(&t.0, "unplaced.html", html).unwrap();
    let unplaced = duplicate("unplaced-copy.html", "unplaced.html");
    // The unplaced source joins the automatic flow first (the fixed duplicate
    // above is not part of that flow). Its copy is fixed to the right of it, stepping past
    // the fixed 600px duplicate at 1600 that its first slot (1200) would touch.
    assert_eq!(placed_at(&t.0, "unplaced.html"), (700.0, 0.0));
    assert_eq!((unplaced.x, unplaced.y), (2300.0, 0.0));
    assert_eq!(unplaced.width, None);
    assert_eq!(unplaced.group, None);
    assert_eq!(unplaced.theme, None);
}


#[cfg(unix)]
#[test]
fn round20_json_snapshot_revisions_follow_the_open_handles() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    assert_eq!(comments_snapshot(&t.0).unwrap().modified, 0);
    assert_eq!(canvas_read(&t.0).unwrap().modified, Some(0));
    let initial_comments = [comment("original")];
    dir.write_atomic(COMMENTS, &serde_json::to_vec(&initial_comments).unwrap())
        .unwrap();
    dir.write_atomic("canvas.json", br#"{"boards":{"home.html":{"x":1,"y":0}}}"#)
        .unwrap();
    let original_comments = comments_snapshot(&t.0).unwrap();
    let original_canvas = canvas_read(&t.0).unwrap();
    let comments_file = dir.open_file(COMMENTS).unwrap();
    let canvas_file = dir.open_file("canvas.json").unwrap();
    dir.rename_file(COMMENTS, "old-comments.json").unwrap();
    dir.rename_file("canvas.json", "old-canvas.json").unwrap();
    dir.write_atomic(COMMENTS, b"[]").unwrap();
    dir.write_atomic("canvas.json", br#"{"boards":{}}"#)
        .unwrap();

    let comments = comments_snapshot_from(comments_file, &dir.checkout_root).unwrap();
    assert_eq!(comments.comments[0].id, "original");
    assert_eq!(comments.modified, original_comments.modified);
    assert_ne!(comments.modified, comments_snapshot(&t.0).unwrap().modified);
    let canvas = canvas_snapshot_from(canvas_file).unwrap();
    assert_eq!(canvas.boards["home.html"].x, 1.0);
    assert_eq!(canvas.modified, original_canvas.modified);
    assert_ne!(canvas.modified, canvas_read(&t.0).unwrap().modified);
}


#[cfg(unix)]
#[test]
fn round20_json_snapshots_reject_changes_during_verified_reads() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    for (name, before, after, limit) in [
        (COMMENTS, "[]", "[ ]", MAX_COMMENTS_FILE),
        (
            "canvas.json",
            r#"{"boards":{}}"#,
            r#"{"boards": {}}"#,
            MAX_SYSTEM,
        ),
    ] {
        dir.write_atomic(name, before.as_bytes()).unwrap();
        let file = dir.open_file(name).unwrap().unwrap();
        let metadata = checked_read_metadata(&file).unwrap();
        fs::write(t.0.join(DIR).join(name), after).unwrap();
        assert_eq!(
            read_stable_bytes(&file, name, limit, &metadata).unwrap_err(),
            format!("{name} changed while reading."),
        );
    }
}


#[cfg(windows)]
#[test]
fn bounded_design_reads_deny_write_and_delete_sharing() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    dir.write_atomic(COMMENTS, b"[]").unwrap();
    let path = t.0.join(DIR).join(COMMENTS);
    let file = dir.open_file(COMMENTS).unwrap().unwrap();
    assert!(fs::write(&path, "[ ]").is_err());
    assert!(fs::remove_file(&path).is_err());
    assert_eq!(
        read_file_bytes(file, COMMENTS, MAX_COMMENTS_FILE).unwrap(),
        b"[]"
    );
    fs::write(&path, "[ ]").unwrap();
    let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
    assert!(dir.open_file(COMMENTS).is_err());
    drop(writer);
}


#[test]
fn metadata_board_writes_follow_actual_board_bounds() {
    let t = checkout();
    let add = |name| {
        tool(
            &t.0,
            "pandacode_design_write",
            &json!({
                "name": name, "html": "<h1>Wide board</h1>", "width": 1920, "group": "Screens",
            }),
        )
        .unwrap();
    };
    add("first.html");
    add("second.html");
    let canvas = canvas_read(&t.0).unwrap();
    let first = &canvas.boards["first.html"];
    let second = &canvas.boards["second.html"];
    assert_eq!(first.x, 0.0);
    assert_eq!(second.x, first.x + first.width.unwrap() + 100.0);

    let updates = serde_json::from_value(json!({"first.html":{"x":9000}})).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    write(
        &t.0,
        "wide.html",
        r#"<meta name="artboard-width" content="2400">"#,
    )
    .unwrap();
    add("third.html");
    let canvas = canvas_read(&t.0).unwrap();
    // wide.html joins the automatic flow in the first row (past second.html, which a
    // repack has not moved yet); third.html, fixed by its width, follows every board.
    assert_eq!(canvas.boards["wide.html"].x, 1920.0 + 100.0 + 1920.0 + 100.0);
    assert_eq!(canvas.boards["third.html"].x, 9000.0 + 1920.0 + 100.0);
}


#[cfg(unix)]
#[test]
fn publication_rejects_substituted_temp_or_destination_entries() {
    let t = checkout();
    let path = t.0.join(DIR);
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    fs::write(path.join("temporary"), b"original").unwrap();
    let file = dir.open_file("temporary").unwrap().unwrap();
    DesignDir::verify_entry(&dir.fd, c"temporary", &file).unwrap();
    fs::rename(path.join("temporary"), path.join("published")).unwrap();
    DesignDir::verify_entry(&dir.fd, c"published", &file).unwrap();
    fs::write(path.join("temporary"), b"replacement").unwrap();
    assert!(DesignDir::verify_entry(&dir.fd, c"temporary", &file).is_err());
    fs::rename(path.join("temporary"), path.join("published")).unwrap();
    assert!(DesignDir::verify_entry(&dir.fd, c"published", &file).is_err());
}


#[test]
fn artboard_snapshot_pairs_new_html_with_the_revision_for_checked_writes() {
    let t = checkout();
    let name = "home.html";
    write(&t.0, name, "<h1>Original</h1>").unwrap();
    let listed = list(&t.0).unwrap().remove(0);

    let html = "<h1>Updated café</h1>";
    let updated = write(&t.0, name, html).unwrap();
    let snapshot = read_snapshot(&t.0, name).unwrap();
    assert_eq!(snapshot.html, html);
    assert_eq!(snapshot.size, html.len() as u64);
    assert_eq!(snapshot.modified, updated.modified);
    assert_ne!(snapshot.modified, listed.modified);

    let edited = "<h1>Edited in Studio</h1>";
    write_ui_checked(
        &t.0,
        name,
        edited,
        Some(snapshot.modified),
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(read(&t.0, name).unwrap(), edited);
}


#[test]
fn stable_read_rejects_same_length_changes_after_initial_metadata() {
    let t = checkout();
    let path = t.0.join("sample");
    fs::write(&path, "old").unwrap();
    let file = fs::File::open(&path).unwrap();
    let before = checked_read_metadata(&file).unwrap();
    let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
    fs::write(&path, "new").unwrap();
    writer
        .set_modified(before.modified().unwrap() - std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        read_stable_bytes(&file, "sample", 100, &before).unwrap_err(),
        "sample changed while reading."
    );
}


#[cfg(unix)]
#[test]
fn staged_artboard_publication_preserves_external_changes() {
    for (place, external) in [
        (false, "external during staging"),
        (true, "external during staging"),
        (true, "<p>New</p>"),
    ] {
        let t = checkout();
        let original = write(&t.0, "home", "<p>Original</p>").unwrap();
        let path = t.0.join(DIR).join("home.html");
        BEFORE_ARTBOARD_PUBLICATION.with_borrow_mut(|hook| {
            let path = path.clone();
            *hook = Some(Box::new(move || fs::write(path, external).unwrap()));
        });
        let error = write_ui_checked(
            &t.0,
            "home",
            "<p>New</p>",
            Some(original.modified),
            None,
            Some(place),
            None,
        )
        .unwrap_err();
        assert!(error.contains("Artboard conflict"), "{error}");
        assert_eq!(fs::read(path).unwrap(), external.as_bytes());
        assert!(canvas_read(&t.0).unwrap().boards.is_empty());
    }
}


#[cfg(unix)]
#[test]
fn artboard_save_refuses_a_displaced_design_directory() {
    for (place, after_publication) in [(false, false), (false, true), (true, false), (true, true)] {
        let t = checkout();
        let original = write(&t.0, "home", "<p>Original</p>").unwrap();
        let live = t.0.join(DIR);
        let displaced = t.0.join("displaced");
        let swapped = std::cell::Cell::new(false);
        let error = with_atomic_write_hook(
            Box::new({
                let live = live.clone();
                let displaced = displaced.clone();
                move |name, published| {
                    if name == "home.html" && published == after_publication && !swapped.replace(true) {
                        fs::rename(&live, &displaced).unwrap();
                        fs::create_dir(&live).unwrap();
                        fs::write(live.join("home.html"), "<p>Replacement</p>").unwrap();
                    }
                    Ok(())
                }
            }),
            || write_ui_checked(&t.0, "home", "<p>New</p>", Some(original.modified), None, Some(place), None),
        )
        .unwrap_err();
        assert!(error.contains("Design folder moved or was replaced"), "{error}");
        assert!(!error.contains("rollback failed"), "{error}");
        assert_eq!(fs::read_to_string(live.join("home.html")).unwrap(), "<p>Replacement</p>");
        assert_eq!(fs::read_to_string(displaced.join("home.html")).unwrap(), "<p>Original</p>");
        assert!(!live.join("canvas.json").exists());
        assert!(!displaced.join("canvas.json").exists());
    }
}

#[cfg(unix)]
#[test]
fn ordinary_artboard_rollback_preserves_external_changes_after_publication() {
    for existing in [false, true] {
        let t = checkout();
        write(&t.0, "other", "<p>Other</p>").unwrap();
        if existing {
            write(&t.0, "home", "<p>Original</p>").unwrap();
        }
        let path = t.0.join(DIR).join("home.html");
        let error = with_atomic_write_hook(
            Box::new({
                let path = path.clone();
                move |name, published| {
                    if name == "home.html" && published {
                        assert_eq!(fs::read(&path).unwrap(), b"<p>New</p>");
                        fs::write(&path, b"external after publication").unwrap();
                        return Err("Injected publication failure".into());
                    }
                    Ok(())
                }
            }),
            || write_ui_checked(&t.0, "home", "<p>New</p>", None, None, None, None),
        )
        .unwrap_err();
        assert!(error.contains("Injected publication failure"), "{error}");
        assert_eq!(fs::read(path).unwrap(), b"external after publication");
    }
}


#[test]
fn round9_delete_rolls_back_metadata_failures() {
    for failed in ["canvas.json", "comments.json"] {
        for after_write in [false, true] {
            let t = round9_delete_fixture();
            let before = round9_delete_bytes(&t);
            let error = with_checkout_lock(&t.0, || {
                delete_with_writer(&t.0, "hero.html", None, |dir, name, bytes| {
                    if name == failed {
                        if after_write {
                            dir.write_atomic(name, bytes)?;
                        }
                        Err("Injected delete failure".into())
                    } else {
                        dir.write_atomic(name, bytes)
                    }
                })
            })
            .unwrap_err();
            assert!(error.contains("Injected delete failure"));
            assert_eq!(
                round9_delete_bytes(&t),
                before,
                "{failed}, after write {after_write}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn round9_repo_source_refuses_symlink_ancestor() {
    let t = checkout();
    let external = checkout();
    fs::write(external.0.join("styles.css"), "body {color:red}").unwrap();
    std::os::unix::fs::symlink(&external.0, t.0.join("src")).unwrap();
    assert!(repo_source(&t.0, "src/styles.css").unwrap().is_none());
    fs::remove_file(t.0.join("src")).unwrap();
    fs::create_dir(t.0.join("src")).unwrap();
    fs::write(t.0.join("src/styles.css"), "body {}").unwrap();
    assert_eq!(
        repo_source(&t.0, "src/styles.css").unwrap().unwrap(),
        "body {}"
    );
}


#[cfg(windows)]
#[test]
fn round8_windows_handles_refuse_hardlinks() {
    use crate::design::file_io::hard_linked_file;

    let t = checkout();
    let outside = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    fs::write(outside.0.join("secret"), b"Secret").unwrap();
    fs::hard_link(outside.0.join("secret"), t.0.join(DIR).join("tokens.json")).unwrap();
    assert!(hard_linked_file(&fs::File::open(outside.0.join("secret")).unwrap()).unwrap());
    assert!(dir.stat_file("tokens.json").is_err());
    assert!(dir.read_bounded("tokens.json", MAX_SYSTEM).is_err());
    assert!(dir.write_atomic("tokens.json", b"Changed").is_err());
    assert!(dir.unlink_file("tokens.json").is_err());
    assert!(system_modified(&t.0).is_err());
    assert!(system_save(&t.0, DesignTokens::default(), "New").is_err());
    assert_eq!(fs::read(outside.0.join("secret")).unwrap(), b"Secret");
}


#[cfg(unix)]
#[test]
fn round8_directory_descriptor_pins_ancestors_and_refuses_links() {
    use std::os::unix::fs::symlink;
    for ancestor in [".pandacode", ".pandacode/design"] {
        let t = checkout();
        let outside = checkout();
        let dir = design_dir(&t.0, true).unwrap().unwrap();
        dir.write_atomic("home.html", b"Original").unwrap();
        assert_eq!(
            dir.read_bounded("home.html", 100).unwrap().as_deref(),
            Some("Original")
        );
        fs::write(outside.0.join("secret"), "Secret").unwrap();
        for hard in [false, true] {
            let path = t.0.join(DIR).join("linked.html");
            if hard {
                fs::hard_link(outside.0.join("secret"), &path).unwrap();
            } else {
                symlink(outside.0.join("secret"), &path).unwrap();
            }
            assert!(dir.stat_file("linked.html").is_err());
            assert!(dir.read_bounded("linked.html", 100).is_err());
            assert!(dir.write_atomic("linked.html", b"Changed").is_err());
            assert!(dir.unlink_file("linked.html").is_err());
            fs::remove_file(path).unwrap();
        }
        let original = t.0.join(ancestor);
        fs::rename(&original, t.0.join("pinned")).unwrap();
        symlink(&outside.0, &original).unwrap();
        assert!(design_dir(&t.0, false).is_err());
        assert!(design_dir(&t.0, true).is_err());
        let error = dir.write_atomic("home.html", b"Displaced").unwrap_err();
        assert!(error.contains("Design folder moved or was replaced"), "{error}");
        assert_eq!(
            dir.read_bounded("home.html", 100).unwrap().as_deref(),
            Some("Original")
        );
        assert!(dir.names().unwrap().contains(&"home.html".into()));
        dir.unlink_file("home.html").unwrap();
        assert!(dir.read_bounded("home.html", 100).unwrap().is_none());
        assert!(!outside.0.join("home.html").exists());
        assert_eq!(fs::read(outside.0.join("secret")).unwrap(), b"Secret");
    }
}


#[test]
fn round6_css_string_loaders_are_rejected() {
    for loader in ["image-set", "-webkit-image-set", "src", "cross-fade"] {
        for name in [loader.to_owned(), loader.to_ascii_uppercase()] {
            let value = format!("{name}(\"https://example.invalid/asset\")");
            assert!(!safe_css_value(&value), "{value}");
            let mut tokens = DesignTokens::default();
            tokens.extra.insert("asset".into(), value);
            assert!(compile_tokens(&tokens).is_err());
        }
    }
}

#[cfg(unix)]
#[test]
fn create_only_keeps_a_board_created_after_the_absence_check() {
    for (place, during_publication) in [(false, false), (true, false), (false, true), (true, true)] {
        let t = checkout();
        let path = t.0.join(DIR).join("new.html");
        let create_foreign = {
            let path = path.clone();
            Box::new(move || fs::write(path, "<p>External board</p>").unwrap())
        };
        if during_publication {
            BEFORE_ARTBOARD_PUBLICATION.with_borrow_mut(|hook| *hook = Some(create_foreign));
        } else {
            AFTER_ARTBOARD_REVISION_CHECK.with_borrow_mut(|hook| *hook = Some(create_foreign));
        }
        let error = write_ui_checked(&t.0, "new", "<p>Studio board</p>", None, Some(true), Some(place), None)
            .unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(fs::read_to_string(path).unwrap(), "<p>External board</p>");
        assert!(canvas_read(&t.0).unwrap().boards.is_empty());
    }
}

/// The agent create carries the absence its first check saw through publication: an editor
/// saving the same filename in between keeps their board, and the write is refused.
#[test]
fn agent_create_keeps_a_board_created_after_the_existence_check() {
    for during_publication in [false, true] {
        let t = checkout();
        let path = t.0.join(DIR).join("new.html");
        let create_foreign = {
            let path = path.clone();
            move || fs::write(path, "<p>External board</p>").unwrap()
        };
        if during_publication {
            AFTER_ARTBOARD_REVISION_CHECK.with_borrow_mut(|hook| *hook = Some(Box::new(create_foreign)));
        } else {
            set_after_tool_existence_check(create_foreign);
        }
        let error = tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name": "new", "html": "<p>Agent board</p>"}),
            Some("thread"),
        )
        .unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(fs::read_to_string(path).unwrap(), "<p>External board</p>");
        assert!(canvas_read(&t.0).unwrap().boards.is_empty());
    }
}
