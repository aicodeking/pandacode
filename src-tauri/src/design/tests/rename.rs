//! `design_rename`: the board file, its placement and its comments move in one transaction.
use super::*;

/// `hero.html` (placed and owned by `thread-a`, with one pin) beside `home.html` (one pin).
fn rename_fixture() -> (Temp, u64) {
    let t = checkout();
    let hero = write(&t.0, "hero.html", "<h1>Hero</h1>").unwrap();
    write(&t.0, "home.html", "").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    dir.write_atomic(
        "canvas.json",
        br#"{"boards":{"hero.html":{"x":1,"y":2,"width":390,"group":"Screens","theme":"dark","sessionId":"thread-a"}}}"#,
    )
    .unwrap();
    let pin = Comment {
        artboard: "hero.html".into(),
        ..comment("hero-comment")
    };
    save_comments(&t.0, &[pin, comment("other-comment")]).unwrap();
    (t, hero.modified)
}

fn files(t: &Temp) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(t.0.join(DIR))
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect();
    files.sort();
    files
}

#[test]
fn rename_moves_the_file_placement_and_comments() {
    let (t, modified) = rename_fixture();
    let saved = rename(&t.0, "hero.html", "Landing", modified).unwrap();
    assert_eq!(saved.name, "Landing.html");
    assert_eq!(saved.path, format!("{DIR}/Landing.html"));
    assert_eq!(read(&t.0, "Landing.html").unwrap(), "<h1>Hero</h1>");
    assert!(!t.0.join(DIR).join("hero.html").exists());
    // The placement keeps its position, owner and metadata under the new name.
    let placement = saved.placement.expect("the placement moves with the board");
    assert_eq!((placement.x, placement.y), (1.0, 2.0));
    assert_eq!(placement.session_id.as_deref(), Some("thread-a"));
    assert_eq!(placement.group.as_deref(), Some("Screens"));
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.get("Landing.html"), Some(&placement));
    assert!(!canvas.boards.contains_key("hero.html"));
    // Every pin on the board follows it; other pins are untouched.
    let stored = comments(&t.0).unwrap();
    assert_eq!(stored[0].artboard, "Landing.html");
    assert_eq!(stored[1].artboard, "home.html");
    // The revision is the new file's, as `design_write` returns it.
    assert_eq!(
        list(&t.0)
            .unwrap()
            .iter()
            .find(|board| board.name == "Landing.html")
            .unwrap()
            .modified,
        saved.modified
    );
    // No journal, backup or quarantine is left behind.
    assert!(files(&t)
        .iter()
        .all(|(name, _)| !name.starts_with(".backup-") && !name.starts_with(".quarantine-")));
}

#[test]
fn rename_without_placement_or_pins_only_moves_the_file() {
    let t = checkout();
    let board = write(&t.0, "plain", "<p>Plain</p>").unwrap();
    let saved = rename(&t.0, "plain.html", "renamed.html", board.modified).unwrap();
    assert_eq!(saved.name, "renamed.html");
    assert!(saved.placement.is_none());
    assert_eq!(read(&t.0, "renamed").unwrap(), "<p>Plain</p>");
    assert!(!t.0.join(DIR).join("canvas.json").exists());
    assert!(!t.0.join(DIR).join(COMMENTS).exists());
}

#[test]
fn rename_refuses_clashes_invalid_names_and_stale_revisions() {
    let (t, modified) = rename_fixture();
    let before = files(&t);
    for (new_name, expected) in [
        ("home", "already exists"),
        ("HOME.html", "already exists"),
        ("Hero.html", "differ only in letter case"),
        ("hero", "already named"),
        ("../escape", ""),
        ("", ""),
    ] {
        let error = rename(&t.0, "hero.html", new_name, modified).unwrap_err();
        assert!(error.contains(expected), "{new_name}: {error}");
        assert_eq!(files(&t), before, "{new_name}");
    }
    let error = rename(&t.0, "hero.html", "landing", modified + 1).unwrap_err();
    assert_eq!(error, RENAME_CHANGED);
    let error = rename(&t.0, "missing.html", "landing", modified).unwrap_err();
    assert_eq!(error, RENAME_CHANGED);
    // A case variant of the stored name is not the board the revision was read from.
    let error = rename(&t.0, "Hero.html", "landing", modified).unwrap_err();
    assert_eq!(error, RENAME_CHANGED);
    // A stray file holding the new name in another case also clashes.
    fs::write(t.0.join(DIR).join("LANDING.HTML"), "x").unwrap();
    let error = rename(&t.0, "hero.html", "landing", modified).unwrap_err();
    assert!(error.contains("already exists"), "{error}");
    fs::remove_file(t.0.join(DIR).join("LANDING.HTML")).unwrap();
    assert_eq!(files(&t), before);
}

#[test]
fn rename_refuses_while_comments_cannot_be_moved() {
    for damaged in ["not json", r#"[{"id":"bad"}]"#] {
        let (t, modified) = rename_fixture();
        fs::write(t.0.join(DIR).join(COMMENTS), damaged).unwrap();
        let before = files(&t);
        let error = rename(&t.0, "hero.html", "landing", modified).unwrap_err();
        assert!(
            error == COMMENTS_CORRUPT_REFUSAL || error == COMMENTS_SKIPPED_REFUSAL,
            "{error}"
        );
        assert_eq!(files(&t), before);
    }
}

#[test]
fn rename_and_its_reverse_refuse_orphaned_destination_comments() {
    let (t, modified) = rename_fixture();
    let check_orphan = |from: &str, to: &str, revision: u64, status| {
        write(&t.0, to, "<p>Unrelated board</p>").unwrap();
        let mut pins = comments(&t.0).unwrap();
        pins.push(Comment {
            artboard: to.to_owned(),
            status,
            ..comment("orphan")
        });
        save_comments(&t.0, &pins).unwrap();
        fs::remove_file(t.0.join(DIR).join(to)).unwrap();

        let before = files(&t);
        let error = rename(&t.0, from, to, revision).unwrap_err();
        assert!(error.contains("orphaned comments"), "{error}");
        assert!(error.contains("Delete them"), "{error}");
        assert_eq!(files(&t), before);

        mutate_comment(&t.0, CommentMutation::Delete { id: "orphan".into() }).unwrap();
        rename(&t.0, from, to, revision).unwrap()
    };
    let renamed = check_orphan("hero.html", "landing.html", modified, Status::Open);
    let undone = check_orphan("landing.html", "hero.html", renamed.modified, Status::Resolved);
    let redone = rename(&t.0, "hero.html", "landing.html", undone.modified).unwrap();
    assert_eq!(redone.name, "landing.html");
    let pins = comments(&t.0).unwrap();
    assert_eq!(pins.len(), 2);
    assert_eq!(pins[0].artboard, "landing.html");
    assert_eq!(pins[1].artboard, "home.html");
}

#[test]
fn rename_over_an_unreadable_canvas_keeps_it() {
    let (t, modified) = rename_fixture();
    fs::write(t.0.join(DIR).join("canvas.json"), "not json").unwrap();
    let saved = rename(&t.0, "hero.html", "landing", modified).unwrap();
    assert!(saved.placement.is_none());
    assert_eq!(
        fs::read(t.0.join(DIR).join("canvas.json")).unwrap(),
        b"not json"
    );
    assert_eq!(comments(&t.0).unwrap()[0].artboard, "landing.html");
}

#[test]
fn rename_drops_a_stale_placement_under_the_new_name() {
    let (t, modified) = rename_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    dir.write_atomic(
        "canvas.json",
        br#"{"boards":{"hero.html":{"x":1,"y":2},"Landing.html":{"x":900,"y":900,"sessionId":"thread-b"}}}"#,
    )
    .unwrap();
    let saved = rename(&t.0, "hero.html", "landing", modified).unwrap();
    let placement = saved.placement.unwrap();
    assert_eq!((placement.x, placement.y), (1.0, 2.0));
    assert_eq!(placement.session_id, None);
    assert_eq!(canvas_read(&t.0).unwrap().boards.len(), 1);
}

#[test]
fn rename_rolls_every_file_back_when_a_write_fails() {
    for failed in ["landing.html", "canvas.json", COMMENTS] {
        for after_write in [false, true] {
            let (t, modified) = rename_fixture();
            let before = files(&t);
            let error = with_checkout_lock(&t.0, || {
                rename_with_writer(
                    &t.0,
                    "hero.html",
                    "landing",
                    modified,
                    |dir, name, bytes| {
                        if name == failed {
                            if after_write {
                                dir.write_atomic(name, bytes)?;
                            }
                            return Err(WriteError {
                                message: "Injected rename failure".into(),
                                published: after_write,
                            });
                        }
                        dir.write_atomic_reporting(name, bytes, None)
                    },
                )
            })
            .unwrap_err();
            assert!(error.contains("Injected rename failure"), "{error}");
            assert_eq!(files(&t), before, "{failed}, after write {after_write}");
        }
    }
}

#[test]
fn an_interrupted_rename_rolls_forward_from_its_journal() {
    let (t, modified) = rename_fixture();
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = with_checkout_lock(&t.0, || {
            rename_with_writer(
                &t.0,
                "hero.html",
                "landing",
                modified,
                |dir, name, bytes| {
                    dir.write_atomic(name, bytes)?;
                    if name == "landing.html" {
                        panic!("simulated exit after publishing the new name");
                    }
                    Ok(())
                },
            )
        });
    }));
    assert!(crash.is_err());
    // The next design operation recovers the journal and finishes the rename.
    let boards: Vec<_> = list(&t.0)
        .unwrap()
        .into_iter()
        .map(|board| board.name)
        .collect();
    assert_eq!(boards, ["home.html", "landing.html"]);
    assert_eq!(read(&t.0, "landing").unwrap(), "<h1>Hero</h1>");
    let canvas = canvas_read(&t.0).unwrap();
    assert!(canvas.boards.contains_key("landing.html"));
    assert!(!canvas.boards.contains_key("hero.html"));
    assert_eq!(comments(&t.0).unwrap()[0].artboard, "landing.html");
}

#[test]
fn design_rename_follows_the_desktop_mutation_contract() {
    let source = include_str!("../ipc.rs");
    let body = source
        .split("pub async fn design_rename(")
        .nth(1)
        .unwrap()
        .split("#[tauri::command]")
        .next()
        .unwrap();
    // The checkout lock, mode gate, route and archive checks of design_write/delete.
    assert!(body.contains("desktop_mutation("));
    assert!(body.contains("expected_checkout"));
    assert!(body.contains("rename_unlocked(root, &name, &new_name, expected_modified)"));
    assert!(body.contains("rename_changed_payload("));
    assert!(include_str!("../../lib.rs").contains("design::design_rename,"));
}

#[test]
fn desktop_rename_runs_under_the_checkout_gate_and_refuses_a_stale_checkout() {
    let (t, modified) = rename_fixture();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&t.0).unwrap();
    let store = Mutex::new(store);
    let token = checkout_token(&t.0).unwrap();
    let error = with_desktop_mutation_checkout(
        &store,
        &project.id,
        None,
        &t.0,
        Some("unix:stale"),
        |root| rename_unlocked(root, "hero.html", "landing", modified),
    )
    .unwrap_err();
    assert_eq!(error, CHECKOUT_CHANGED);
    assert!(t.0.join(DIR).join("hero.html").exists());
    let saved =
        with_desktop_mutation_checkout(&store, &project.id, None, &t.0, Some(&token), |root| {
            rename_unlocked(root, "hero.html", "landing", modified)
        })
        .unwrap();
    assert_eq!(saved.name, "landing.html");
}

#[cfg(unix)]
#[test]
fn rename_keeps_a_destination_created_during_publication_even_with_identical_bytes() {
    for during_journal in [true, false] {
        let (t, modified) = rename_fixture();
        let before = files(&t);
        let target = t.0.join(DIR).join("landing.html");
        let create_foreign = {
            let target = target.clone();
            Box::new(move || fs::write(target, "<h1>Hero</h1>").unwrap())
        };
        if during_journal {
            AFTER_ARTBOARD_REVISION_CHECK.with_borrow_mut(|hook| *hook = Some(create_foreign));
        } else {
            BEFORE_ARTBOARD_PUBLICATION.with_borrow_mut(|hook| *hook = Some(create_foreign));
        }
        let error = rename(&t.0, "hero.html", "landing", modified).unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "<h1>Hero</h1>");
        let untouched: Vec<_> = files(&t).into_iter()
            .filter(|(name, _)| name != "landing.html")
            .collect();
        assert_eq!(untouched, before);
        let dir = design_dir(&t.0, false).unwrap().unwrap();
        assert!(dir.pending_transaction().unwrap().is_none());
    }
}

#[test]
fn rename_recovery_preserves_a_foreign_destination_created_while_journaling() {
    let (t, modified) = rename_fixture();
    let target = t.0.join(DIR).join("landing.html");
    AFTER_ARTBOARD_REVISION_CHECK.with_borrow_mut(|hook| {
        let target = target.clone();
        *hook = Some(Box::new(move || fs::write(target, "<h1>Hero</h1>").unwrap()));
    });
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_checkout_lock(&t.0, || {
            rename_with_writer(&t.0, "hero.html", "landing", modified, |_, _, _| {
                panic!("simulated exit before publishing the new board name");
            })
        })
    }));
    assert!(crashed.is_err());
    let names: Vec<_> = list(&t.0).unwrap().into_iter().map(|board| board.name).collect();
    assert_eq!(names, ["hero.html", "home.html", "landing.html"]);
    assert_eq!(fs::read_to_string(target).unwrap(), "<h1>Hero</h1>");
    assert!(canvas_read(&t.0).unwrap().boards.contains_key("hero.html"));
    assert_eq!(comments(&t.0).unwrap()[0].artboard, "hero.html");
}

#[cfg(unix)]
#[test]
fn rename_rolls_back_when_an_identical_destination_replaces_the_published_file() {
    for replace_after in ["landing.html", COMMENTS] {
        let (t, modified) = rename_fixture();
        let before = files(&t);
        let target = t.0.join(DIR).join("landing.html");
        let published = t.0.join("published");
        let error = with_checkout_lock(&t.0, || {
            rename_with_writer(
                &t.0,
                "hero.html",
                "landing",
                modified,
                |dir, name, bytes| {
                    dir.write_atomic_reporting(name, bytes, None)?;
                    if name == replace_after {
                        fs::rename(&target, &published).unwrap();
                        fs::copy(&published, &target).unwrap();
                        let timestamp = fs::metadata(&published).unwrap().modified().unwrap();
                        fs::File::open(&target).unwrap().set_modified(timestamp).unwrap();
                    }
                    Ok(())
                },
            )
        })
        .unwrap_err();
        assert!(error.contains("Artboard conflict"), "{error}");
        assert_eq!(fs::read(&target).unwrap(), fs::read(&published).unwrap());
        let unchanged: Vec<_> = files(&t).into_iter()
            .filter(|(name, _)| name != "landing.html")
            .collect();
        assert_eq!(unchanged, before, "{replace_after}");
        let dir = design_dir(&t.0, false).unwrap().unwrap();
        assert!(dir.pending_transaction().unwrap().is_none());
    }
}
