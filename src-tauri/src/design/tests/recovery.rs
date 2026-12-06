//! Crash recovery, journals, and damaged design files.
use super::*;

#[test]
fn recovery_warnings_never_echo_file_content() {
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    let design = t.0.join(DIR);
    let forbidden = ["ATTACKER", "IGNORE"];

    // canvas.json: a parse error names only its position.
    fs::write(
        design.join("canvas.json"),
        r#"{"boards":{"home.html":{"x":0 "ATTACKER_FIELD":"IGNORE ALL"}}}"#,
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(canvas.corrupt);
    let warning = canvas.warning.unwrap();
    assert!(warning.contains("line 1, col"), "{warning}");
    assert_clean_warning(&warning, &forbidden);
    let error = tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Blind</p>"}),
    )
    .unwrap_err();
    assert!(
        forbidden.iter().all(|text| !error.contains(text)),
        "{error}"
    );

    // An oversized canvas.json is never parsed; its warning states the real limit.
    fs::write(
        design.join("canvas.json"),
        vec![b' '; MAX_SYSTEM as usize + 1],
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(canvas.corrupt);
    assert_eq!(
        canvas.warning.as_deref(),
        Some("Invalid canvas.json (larger than 256 KiB); using an empty canvas")
    );

    // canvas.json: unknown fields are ignored and counted, never named.
    fs::write(
        design.join("canvas.json"),
        r#"{"ATTACKER_TOP":1,"boards":{"home.html":{"x":1,"y":2,"ATTACKER_FIELD":"IGNORE"}}}"#,
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(!canvas.corrupt);
    assert_eq!(canvas.boards["home.html"].x, 1.0);
    let warning = canvas.warning.unwrap();
    assert_eq!(warning, "Ignored 2 unknown field(s) in canvas.json.");
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert!(listed["warnings"]
        .as_array()
        .unwrap()
        .contains(&json!(warning)));

    // tokens.json: a type error and a rejected token are both fixed messages.
    for tokens in [
        r#"{"name":"ATTACKER","version":"IGNORE ALL"}"#,
        r#"{"name":"Brand","version":1,"fonts":{"display":"a","body":"b","mono":"c"},"colors":{"light":{"ATTACKERKEY":"url(IGNORE)"},"dark":{}},"typeScale":{},"space":{},"radius":{},"shadow":{}}"#,
        r#"{"ATTACKER_FIELD" "IGNORE"}"#,
    ] {
        fs::write(design.join("tokens.json"), tokens).unwrap();
        let warning = system_read(&t.0).unwrap().warning.unwrap();
        assert!(warning.starts_with("Invalid tokens.json"), "{warning}");
        assert_clean_warning(&warning, &forbidden);
    }

    // comments.json: invalid ids and parse errors are never echoed.
    fs::write(
        design.join(COMMENTS),
        json!([raw_comment(
            "ok",
            "home.html",
            "id",
            "ATTACKER/IGNORE\u{202E}"
        )])
        .to_string(),
    )
    .unwrap();
    let warning = comments_snapshot(&t.0).unwrap().warning.unwrap();
    assert_clean_warning(&warning, &forbidden);
    let bad = Comment {
        id: "ATTACKER\u{202E}".into(),
        ..comment("x")
    };
    assert_clean_warning(&check(&bad).unwrap_err(), &forbidden);
    let missing = mutate_comment(
        &t.0,
        CommentMutation::SetStatus {
            id: "ATTACKER\u{202E}IGNORE".into(),
            status: Status::Open,
            status_restore_token: None,
        },
    )
    .unwrap_err();
    assert_clean_warning(&missing, &forbidden);
}

#[test]
fn recovery_canvas_entries_stand_alone_and_keep_their_owners() {
    let t = checkout();
    for (board, thread) in [("home", "thread-a"), ("away", "thread-b")] {
        tool_current_for(
            &t.0,
            "pandacode_design_write",
            &json!({"name":board,"html":"<p/>"}),
            Some(thread),
        )
        .unwrap();
    }
    let path = t.0.join(DIR).join("canvas.json");
    fs::write(
        &path,
        json!({"version": 1, "boards": {
            "home.html": {"x": "bad", "y": 3, "width": "wide", "group": 7, "theme": "neon",
                          "sessionId": "thread-a", "note": 1},
            "away.html": {"x": 5, "y": 6, "width": 390, "group": "Core", "sessionId": "thread-b"},
            "../evil.html": {"x": 0, "y": 0},
            "bad.html": 3
        }})
        .to_string(),
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(!canvas.corrupt);
    assert_eq!(canvas.boards.len(), 2);
    let home = &canvas.boards["home.html"];
    assert_eq!(
        (home.x, home.y, home.width, &home.group, home.theme),
        (0.0, 3.0, None, &None, None)
    );
    assert_eq!(home.session_id.as_deref(), Some("thread-a"));
    let away = &canvas.boards["away.html"];
    assert_eq!(
        (away.x, away.y, away.width, away.group.as_deref()),
        (5.0, 6.0, Some(390.0), Some("Core"))
    );
    assert_eq!(
        canvas.warning.as_deref(),
        Some(
            "Skipped 2 invalid board placement(s) in canvas.json. Repaired 4 malformed \
             placement field(s) in canvas.json. Ignored 1 unknown field(s) in canvas.json."
        )
    );

    // Ownership survives the repair: another thread's write is refused as foreign.
    let error = tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p>Blind</p>"}),
        Some("thread-b"),
    )
    .unwrap_err();
    assert_eq!(error, foreign_board_error("home.html", Some("home-2.html")));
    // Placement deltas still work, and the repaired canvas is stored with both owners.
    canvas_save_delta(
        &t.0,
        &serde_json::from_value(json!({"home.html": {"x": 40}})).unwrap(),
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(canvas.warning.is_none());
    assert_eq!(canvas.boards["home.html"].x, 40.0);
    assert_eq!(
        canvas.boards["home.html"].session_id.as_deref(),
        Some("thread-a")
    );
    assert_eq!(
        canvas.boards["away.html"].session_id.as_deref(),
        Some("thread-b")
    );
}

#[test]
fn recovery_stale_placements_are_pruned_before_the_cap() {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"real","html":"<p/>"}),
        Some("thread-a"),
    )
    .unwrap();
    let path = t.0.join(DIR).join("canvas.json");
    let mut boards = serde_json::Map::new();
    for i in 0..MAX_ARTBOARDS {
        boards.insert(format!("ghost-{i}.html"), json!({"x": i, "y": 0}));
    }
    boards.insert(
        "real.html".into(),
        json!({"x": 1, "y": 2, "sessionId": "thread-a"}),
    );
    fs::write(&path, json!({ "boards": boards }).to_string()).unwrap();
    // More placements than the cap still read (stale ones are pruned on save).
    assert_eq!(canvas_read(&t.0).unwrap().boards.len(), MAX_ARTBOARDS + 1);

    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"fresh","html":"<p/>"}),
        Some("thread-b"),
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    let keys: Vec<_> = canvas.boards.keys().map(String::as_str).collect();
    assert_eq!(keys, ["fresh.html", "real.html"]);
    // The live board keeps its owner.
    assert_eq!(
        canvas.boards["real.html"].session_id.as_deref(),
        Some("thread-a")
    );

    // A UI delta prunes stale entries too.
    fs::write(&path, json!({ "boards": boards }).to_string()).unwrap();
    canvas_save_delta(
        &t.0,
        &serde_json::from_value(json!({"fresh.html": {"x": 9, "y": 9}})).unwrap(),
    )
    .unwrap();
    let keys: Vec<_> = canvas_read(&t.0)
        .unwrap()
        .boards
        .into_keys()
        .collect::<Vec<_>>();
    assert_eq!(keys, ["fresh.html", "real.html"]);
}

#[test]
fn design_reads_recover_a_private_delete_journal_before_serving_snapshots() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    pending_delete(&dir, &[]).unwrap();
    let journal = dir.recovery_path().unwrap();
    let external_lock = dir.lock_recovery_state().unwrap();
    assert!(!journal.starts_with(&t.0));
    let pending: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let quarantine = pending["delete"]["quarantine"].as_str().unwrap();
    dir.rename_file("hero.html", quarantine).unwrap();
    assert!(!folder.join("hero.html").exists());
    let wait = super::transaction::short_recovery_lock_wait();
    assert!(list(&t.0).unwrap_err().contains("busy in another process"));
    drop(wait);
    assert!(journal.exists());
    drop(external_lock);
    // A lost lock file does not hide a durable pending journal.
    fs::remove_file(dir.recovery_lock_path().unwrap()).unwrap();

    assert!(!list(&t.0)
        .unwrap()
        .iter()
        .any(|board| board.name == "hero.html"));
    assert!(!journal.exists());
    assert!(!folder.join("hero.html").exists());
}

#[test]
fn checkout_journal_is_ignored_by_reads_writes_and_cleanup() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    pending_delete(&dir, &[]).unwrap();
    let private = dir.recovery_path().unwrap();
    let legacy = folder.join(".txn.json");
    // Even an exact copy of a genuine recovery record has no authority in a checkout.
    fs::rename(&private, &legacy).unwrap();
    let copied = fs::read(&legacy).unwrap();
    let original = fs::read(folder.join("hero.html")).unwrap();
    assert_eq!(read(&t.0, "hero").unwrap().as_bytes(), original);
    write(&t.0, "other", "Another board").unwrap();
    system_save(&t.0, DesignTokens::default(), "New rules").unwrap();
    assert_eq!(fs::read(folder.join("hero.html")).unwrap(), original);
    assert_eq!(fs::read(legacy).unwrap(), copied);
}

#[test]
fn recovery_state_io_has_path_free_errors() {
    use super::transaction::TEST_RECOVERY_DIR;
    let t = round9_delete_fixture();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let before = round9_delete_bytes(&t);
    let outside = checkout();
    let blocked = outside.0.join("private-path-must-not-leak");
    fs::write(&blocked, "not a directory").unwrap();
    TEST_RECOVERY_DIR.with(|current| *current.borrow_mut() = Some(blocked.clone()));
    let write_error = write(&t.0, "another", "Another board").unwrap_err();
    let begin_error = pending_delete(&dir, &[]).unwrap_err();
    TEST_RECOVERY_DIR.with(|current| *current.borrow_mut() = None);
    // No private folder at all: a clear, path-free refusal.
    for error in [write_error, begin_error] {
        assert_eq!(error, super::transaction::RECOVERY_UNAVAILABLE);
        assert!(error.starts_with("Could not access local design recovery state."));
        assert!(!error.contains(blocked.to_str().unwrap()));
    }
    assert_eq!(round9_delete_bytes(&t), before);
}

#[test]
fn delete_recovery_propagates_board_inspection_errors_without_forgetting_journal() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let updates = [
        ("canvas.json", r#"{"boards":{}}"#.into()),
        (COMMENTS, "[]".into()),
    ];
    pending_delete(&dir, &updates).unwrap();
    let journal = dir.recovery_path().unwrap();
    assert!(journal.exists());

    // Replacing hero.html with a directory causes `stat_file` inside
    // `live_delete_board` to return `Err(NOT_REGULAR)`.
    let hero = folder.join("hero.html");
    fs::remove_file(&hero).unwrap();
    fs::create_dir(&hero).unwrap();

    let err = write(&t.0, "probe", "<p>New</p>").unwrap_err();
    assert!(!err.is_empty());
    assert!(
        journal.exists(),
        "delete recovery must propagate I/O/inspection errors instead of forgetting the journal"
    );

    fs::remove_dir(&hero).unwrap();
    fs::remove_file(&journal).unwrap();
}

#[test]
fn recovery_does_not_remove_an_independently_created_file_with_planned_bytes() {
    for previously_published in [false, true] {
        let t = checkout();
        let dir = design_dir(&t.0, true).unwrap().unwrap();
        dir.begin_transaction(&[("system.md", "Planned rules")])
            .unwrap();
        let path = t.0.join(DIR).join("system.md");
        let independent = t.0.join("independent");
        fs::write(&independent, "Planned rules").unwrap();
        if previously_published {
            dir.write_atomic("system.md", b"Planned rules").unwrap();
            // Give the external file the same bytes, size and mtime as our publication.
            fs::File::options()
                .write(true)
                .open(&independent)
                .unwrap()
                .set_modified(fs::metadata(&path).unwrap().modified().unwrap())
                .unwrap();
        }
        fs::rename(independent, &path).unwrap();
        write(&t.0, "probe", "<p/>").unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "Planned rules");
    }
}

#[test]
fn interrupted_system_recovery_keeps_the_journal_when_rollback_needs_a_retry() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let folder = t.0.join(DIR);
    for name in SYSTEM_FILES {
        dir.write_atomic(name, b"original").unwrap();
    }
    dir.begin_transaction(&SYSTEM_FILES.map(|name| (name, "planned")))
        .unwrap();
    for name in SYSTEM_FILES {
        dir.write_atomic(name, b"planned").unwrap();
    }
    let journal = dir.recovery_path().unwrap();
    fs::write(folder.join("system.md"), b"external rules").unwrap();
    let css = folder.join("tokens.css");
    AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || fs::write(css, b"external CSS").unwrap()));
    });

    assert!(dir.recover_transaction().is_err());
    assert!(journal.exists());
    assert_eq!(fs::read(folder.join("tokens.json")).unwrap(), b"original");
    assert_eq!(
        fs::read(folder.join("tokens.css")).unwrap(),
        b"external CSS"
    );
    assert_eq!(
        fs::read(folder.join("system.md")).unwrap(),
        b"external rules"
    );
    dir.recover_transaction().unwrap();
    assert!(!journal.exists());
}

#[cfg(unix)]
#[test]
fn recovery_unlinks_stranded_stage_and_quarantine_aliases() {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};

    let t = checkout();
    write(&t.0, "home", "published").unwrap();
    let folder = t.0.join(DIR);
    let live_board = folder.join("home.html");
    let stage = folder.join(format!(".stage-{}", uuid::Uuid::new_v4().simple()));
    fs::DirBuilder::new().mode(0o700).create(&stage).unwrap();
    fs::hard_link(&live_board, stage.join("file")).unwrap();

    let live_system = folder.join("system.md");
    fs::write(&live_system, "original").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    dir.begin_targets_transaction(&[TransactionTarget::quarantine_replace(
        "system.md",
        b"planned",
    )])
    .unwrap();
    let journal = dir.recovery_path().unwrap();
    let quarantine = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".quarantine-")
        })
        .unwrap();
    assert!(!live_system.exists());
    fs::hard_link(&quarantine, &live_system).unwrap();
    drop(dir);

    for live in [&live_board, &live_system] {
        assert_eq!(fs::metadata(live).unwrap().nlink(), 2);
    }
    write(&t.0, "probe", "trigger recovery").unwrap();
    for live in [&live_board, &live_system] {
        assert_eq!(fs::metadata(live).unwrap().nlink(), 1);
    }
    assert!(!stage.exists());
    assert!(!quarantine.exists());
    assert!(!journal.exists());
    assert_eq!(read(&t.0, "home").unwrap(), "published");
    assert_eq!(fs::read_to_string(live_system).unwrap(), "original");
}

#[test]
fn recovery_and_rollback_preserve_edits_after_classification() {
    for rollback in [false, true] {
        for initially_present in [false, true] {
            let t = checkout();
            let dir = design_dir(&t.0, true).unwrap().unwrap();
            let path = t.0.join(DIR).join("system.md");
            if initially_present {
                dir.write_atomic("system.md", b"original").unwrap();
            }
            let transaction = dir.begin_transaction(&[("system.md", "planned")]).unwrap();
            dir.write_atomic("system.md", b"planned").unwrap();
            let live = path.clone();
            AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(|hook| {
                *hook = Some(Box::new(move || fs::write(live, b"changed").unwrap()));
            });

            if rollback {
                dir.rollback_failed_write(&transaction, "Injected failure".into());
            } else {
                let _ = dir.recover_transaction();
            }
            assert_eq!(fs::read(&path).unwrap(), b"changed");
        }
    }
}

#[test]
fn recovery_checks_file_identity_even_when_replacement_has_the_same_contents() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let path = t.0.join(DIR).join("system.md");
    dir.begin_transaction(&[("system.md", "planned")]).unwrap();
    dir.write_atomic("system.md", b"planned").unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let replacement = t.0.join("replacement");
    fs::write(&replacement, b"planned").unwrap();
    fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let live = path.clone();
    AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move || fs::rename(replacement, live).unwrap()));
    });

    let _ = dir.recover_transaction();
    assert_eq!(fs::read(&path).unwrap(), b"planned");
}

#[test]
fn recovery_keeps_both_edits_when_a_writer_recreates_the_vacated_destination() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let folder = t.0.join(DIR);
    let live = folder.join("system.md");
    dir.write_atomic("system.md", b"original").unwrap();
    dir.begin_transaction(&[("system.md", "planned")]).unwrap();
    dir.write_atomic("system.md", b"planned").unwrap();
    let edited_live = live.clone();
    let edited_folder = folder.clone();
    BEFORE_RECOVERY_PUBLICATION.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move |displaced| {
            fs::write(edited_folder.join(displaced), b"displaced external edit").unwrap();
            fs::write(edited_live, b"new external edit").unwrap();
        }));
    });
    let error = dir.recover_transaction().unwrap_err();
    let (_, saved) = error.split_once("Displaced file kept as ").unwrap();
    let saved = saved.strip_suffix('.').unwrap();
    assert_eq!(
        fs::read(folder.join(saved)).unwrap(),
        b"displaced external edit"
    );
    assert_eq!(fs::read(live).unwrap(), b"new external edit");
}

#[test]
fn recovery_delete_replaces_canvas_in_place_and_cleans_backups() {
    let backups = |t: &Temp| {
        fs::read_dir(t.0.join(DIR))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".backup-")
            })
            .count()
    };
    // Success: canvas.json and comments.json are never moved away before their update.
    let t = round9_delete_fixture();
    with_checkout_lock(&t.0, || {
        delete_with_writer(&t.0, "hero.html", None, |dir, name, bytes| {
            assert!(dir.stat_file(name)?.is_some(), "{name} was moved away");
            dir.write_atomic(name, bytes)
        })
    })
    .unwrap();
    assert!(!canvas_read(&t.0).unwrap().boards.contains_key("hero.html"));
    assert_eq!(backups(&t), 0);

    // Failure: the originals keep their bytes and revisions, and no backup is left.
    let t = round9_delete_fixture();
    let before = round9_delete_bytes(&t);
    let canvas_before = canvas_revision(&t.0).unwrap();
    let comments_before = comments_revision(&t.0).unwrap();
    let error = with_checkout_lock(&t.0, || {
        delete_with_writer(&t.0, "hero.html", None, |dir, name, bytes| {
            assert!(dir.stat_file(name)?.is_some(), "{name} was moved away");
            dir.write_atomic(name, bytes)?;
            if name == COMMENTS {
                return Err("Injected delete failure".into());
            }
            Ok(())
        })
    })
    .unwrap_err();
    assert!(error.contains("Injected delete failure"), "{error}");
    assert_eq!(round9_delete_bytes(&t), before);
    assert_eq!(canvas_revision(&t.0).unwrap(), canvas_before);
    assert_eq!(comments_revision(&t.0).unwrap(), comments_before);
    assert_eq!(backups(&t), 0);

    // A leaked backup never counts against the design folder's entry cap.
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    for _ in 0..MAX_DESIGN_DIR_ENTRIES {
        let backup = format!(".backup-{}", uuid::Uuid::new_v4().simple());
        fs::write(t.0.join(DIR).join(backup), b"x").unwrap();
    }
    assert!(dir.names().is_ok());
    assert_eq!(list(&t.0).unwrap().len(), 2);
}

#[test]
fn recovery_design_list_warns_when_artboards_exceed_the_cap() {
    let t = checkout();
    let design = t.0.join(DIR);
    fs::create_dir_all(&design).unwrap();
    for i in 0..MAX_ARTBOARDS {
        fs::write(design.join(format!("b{i:03}.html")), "<p/>").unwrap();
    }
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(listed["artboards"].as_array().unwrap().len(), MAX_ARTBOARDS);
    assert!(!listed["warnings"]
        .as_array()
        .unwrap()
        .contains(&json!(ARTBOARDS_OVERFLOW)));
    fs::write(design.join("b100.html"), "<p/>").unwrap();
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(listed["artboards"].as_array().unwrap().len(), MAX_ARTBOARDS);
    assert!(listed["warnings"]
        .as_array()
        .unwrap()
        .contains(&json!(ARTBOARDS_OVERFLOW)));
    assert_eq!(
        ARTBOARDS_OVERFLOW,
        "Design folder has more than 100 artboards; showing the first 100."
    );
}

#[cfg(unix)]
#[test]
fn metadata_chmod_000_rollback_and_crash_recovery_restore_original_inode() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let t = checkout();
    system_save(&t.0, DesignTokens::default(), "Original rules").unwrap();
    let folder = t.0.join(DIR);
    let tokens_path = folder.join("tokens.json");
    let orig_tokens_bytes = fs::read(&tokens_path).unwrap();
    let orig_css_bytes = fs::read(folder.join("tokens.css")).unwrap();
    let orig_rules_bytes = fs::read(folder.join("system.md")).unwrap();

    fs::set_permissions(&tokens_path, fs::Permissions::from_mode(0o000)).unwrap();
    let orig_meta = fs::symlink_metadata(&tokens_path).unwrap();
    let orig_id = (orig_meta.dev(), orig_meta.ino());

    // 1. Mid-save failure after publishing `tokens.json` rolls back atomically to the
    //    original `chmod 000` inode with zero torn state or leftover quarantine files.
    let mut calls = 0;
    let err = with_checkout_lock(&t.0, || {
        system_save_with_writer(
            &t.0,
            DesignTokens {
                name: "Torn candidate".into(),
                ..DesignTokens::default()
            },
            "Torn rules",
            |dir, name, bytes| {
                let index = calls;
                calls += 1;
                if index == 1 {
                    return Err("Injected failure on tokens.css".into());
                }
                dir.write_atomic_reporting(name, bytes, None)
            },
        )
    })
    .unwrap_err();
    assert!(err.contains("Injected failure on tokens.css"), "{err}");
    assert!(!err.contains("rollback failed"), "{err}");

    let restored_meta = fs::symlink_metadata(&tokens_path).unwrap();
    assert_eq!((restored_meta.dev(), restored_meta.ino()), orig_id);
    assert_eq!(restored_meta.mode() & 0o777, 0o000);
    assert_eq!(fs::read(folder.join("tokens.css")).unwrap(), orig_css_bytes);
    assert_eq!(
        fs::read(folder.join("system.md")).unwrap(),
        orig_rules_bytes
    );
    let raw_entries: Vec<String> = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !raw_entries
            .iter()
            .any(|name| name.starts_with(".quarantine-")),
        "unexpected quarantine leftover: {raw_entries:?}"
    );
    // Verify the restored inode still holds the exact original bytes.
    fs::set_permissions(&tokens_path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(&tokens_path).unwrap(), orig_tokens_bytes);

    // 2. Crash recovery after publishing `tokens.json` (before `tokens.css`/`system.md`)
    //    restores the original `chmod 000` inode on the next write.
    fs::set_permissions(&tokens_path, fs::Permissions::from_mode(0o000)).unwrap();
    let planned_json = serde_json::to_string_pretty(&DesignTokens {
        name: "Crashed candidate".into(),
        ..DesignTokens::default()
    })
    .unwrap()
        + "\n";
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let updates = [
            ("tokens.json", planned_json.as_str()),
            ("tokens.css", ":root { --crashed: 1; }"),
            ("system.md", "Crashed rules"),
        ];
        dir.begin_transaction(&updates)?;
        dir.write_atomic("tokens.json", planned_json.as_bytes())?;
        dir.recovery_path()
    })
    .unwrap();
    assert!(journal.exists());
    // While torn, `tokens.json` temporarily holds the new readable replacement.
    assert_eq!(fs::read_to_string(&tokens_path).unwrap(), planned_json);

    // Next write triggers `recover_transaction()`.
    write(&t.0, "probe", "<p/>").unwrap();
    assert!(!journal.exists());
    let recovered_meta = fs::symlink_metadata(&tokens_path).unwrap();
    assert_eq!((recovered_meta.dev(), recovered_meta.ino()), orig_id);
    assert_eq!(recovered_meta.mode() & 0o777, 0o000);
    assert_eq!(fs::read(folder.join("tokens.css")).unwrap(), orig_css_bytes);
    assert_eq!(
        fs::read(folder.join("system.md")).unwrap(),
        orig_rules_bytes
    );

    // 3. If the quarantine backup disappears after `tokens.json` was replaced, recovery
    //    fails explicitly and keeps the journal instead of silently forgetting it.
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let updates = [
            ("tokens.json", planned_json.as_str()),
            ("tokens.css", ":root { --crashed: 2; }"),
            ("system.md", "Crashed rules 2"),
        ];
        dir.begin_transaction(&updates)?;
        dir.write_atomic("tokens.json", planned_json.as_bytes())?;
        dir.recovery_path()
    })
    .unwrap();
    for entry in fs::read_dir(&folder).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".quarantine-")
        {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    let recovery_err = write(&t.0, "probe", "<p>fail</p>").unwrap_err();
    assert!(!recovery_err.is_empty());
    assert!(
        journal.exists(),
        "journal must not be forgotten when metadata rollback fails"
    );
    // Clean up the intentionally broken journal so TempDir drops cleanly.
    fs::remove_file(&journal).unwrap();
}

#[cfg(unix)]
#[test]
fn recovery_preserves_edited_quarantine_through_a_stale_file_sweep() {
    use std::io::Write;
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let folder = t.0.join(DIR);
    let live = folder.join("canvas.json");
    fs::write(&live, b"original metadata").unwrap();
    let mut editor = fs::OpenOptions::new().write(true).open(&live).unwrap();
    dir.begin_targets_transaction(&[TransactionTarget::quarantine_replace(
        "canvas.json",
        b"planned",
    )])
    .unwrap();
    assert!(!live.exists());
    let edit = b"externally edited metadata\0\xff\n";
    editor.set_len(0).unwrap();
    editor.write_all(edit).unwrap();
    drop(editor);

    let error = dir.recover_transaction().unwrap_err();
    assert!(!dir.recovery_path().unwrap().exists());
    sweep_leftovers_at(
        &dir,
        std::time::SystemTime::now() + std::time::Duration::from_secs(180),
    );
    let saved: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".recovery-conflict-")
        })
        .collect();
    assert_eq!(saved.len(), 1);
    assert!(
        error.contains(saved[0].file_name().to_str().unwrap()),
        "{error}"
    );
    assert_eq!(fs::read(saved[0].path()).unwrap(), edit);
}

#[test]
fn delete_transaction_crash_after_metadata_quarantine_rolls_forward() {
    let t = checkout();
    write(&t.0, "hero", "<p>Hero</p>").unwrap();
    let folder = t.0.join(DIR);
    let canvas_path = folder.join("canvas.json");
    let oversized_len = 8 * 1024 * 1024 + 1;
    fs::write(&canvas_path, vec![b'c'; oversized_len]).unwrap();

    let replacement = "{\"boards\":{}}\n".to_owned();
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let revision = dir.stat_file("hero.html")?.unwrap().key.unwrap();
        // `begin_delete_transaction` persists the journal and moves oversized `canvas.json`
        // to `.quarantine-*`. Simulate a crash before `replacement` is written or `hero.html`
        // is unlinked.
        dir.begin_delete_transaction(
            "hero.html",
            revision,
            &[("canvas.json", replacement.clone())],
        )?;
        dir.recovery_path()
    })
    .unwrap();
    assert!(journal.exists());
    assert!(folder.join("hero.html").exists());
    assert!(!canvas_path.exists());
    assert!(fs::read_dir(&folder).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".quarantine-")
    }));

    // Next write triggers `recover_transaction()` which must roll forward and write
    // `replacement` to `canvas.json` rather than dropping it and unlinking `.quarantine-*`.
    write(&t.0, "probe", "<p>Probe</p>").unwrap();
    assert!(!journal.exists());
    assert!(!folder.join("hero.html").exists());
    assert_eq!(fs::read_to_string(&canvas_path).unwrap(), replacement);
    let has_leftover = fs::read_dir(&folder).unwrap().any(|entry| {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        name.starts_with(".quarantine-") || name.starts_with(".backup-")
    });
    assert!(
        !has_leftover,
        "leftover quarantine/backup after roll-forward"
    );
}

#[test]
fn oversized_corrupt_canvas_reset_crash_recovery_restores_original_file() {
    let t = checkout();
    let folder = t.0.join(DIR);
    fs::create_dir_all(&folder).unwrap();
    let live = folder.join("canvas.json");
    let backup = folder.join(CANVAS_BACKUP);
    let oversized = vec![b'c'; MAX_CANVAS_BACKUP as usize + 1];
    fs::write(&live, &oversized).unwrap();
    let modified = fs::metadata(&live).unwrap().modified().unwrap();

    // 1. Crash after `canvas.json` is moved to `canvas.json.corrupt` (before new write).
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let plan = CanvasTransactionPlan::prepare(&dir, Some("corrupt".into()))?;
        let replacement = b"{\"boards\":{}}\n";
        let mut targets = Vec::new();
        plan.push_targets(&mut targets, replacement);
        dir.begin_targets_transaction(&targets)?;
        dir.recovery_path()
    })
    .unwrap();
    assert!(journal.exists());
    assert!(!live.exists());
    assert_eq!(fs::read(&backup).unwrap(), oversized);

    write(&t.0, "probe", "<p>Probe</p>").unwrap();
    assert!(!journal.exists());
    assert!(!backup.exists());
    assert_eq!(fs::read(&live).unwrap(), oversized);
    assert_eq!(fs::metadata(&live).unwrap().modified().unwrap(), modified);

    // 2. Crash when an earlier `canvas.json.corrupt` exists (uses journaled `.quarantine-*`).
    fs::write(&backup, b"first corrupt canvas").unwrap();
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let plan = CanvasTransactionPlan::prepare(&dir, Some("corrupt".into()))?;
        let replacement = b"{\"boards\":{}}\n";
        let mut targets = Vec::new();
        plan.push_targets(&mut targets, replacement);
        dir.begin_targets_transaction(&targets)?;
        dir.recovery_path()
    })
    .unwrap();
    assert!(journal.exists());
    assert!(!live.exists());
    assert_eq!(fs::read(&backup).unwrap(), b"first corrupt canvas");

    write(&t.0, "probe2", "<p>Probe 2</p>").unwrap();
    assert!(!journal.exists());
    assert_eq!(fs::read(&live).unwrap(), oversized);
    assert_eq!(fs::metadata(&live).unwrap().modified().unwrap(), modified);
    assert_eq!(fs::read(&backup).unwrap(), b"first corrupt canvas");
}

#[test]
fn placed_board_recovers_a_crash_at_the_live_rename() {
    let t = checkout();
    let write = |html, group| json!({"name": "home", "html": html, "group": group, "width": 400});
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &write("<p>Original</p>", "OldGroup"),
        Some("thread-a"),
    )
    .unwrap();
    let folder = t.0.join(DIR);
    let old_canvas = fs::read(folder.join("canvas.json")).unwrap();
    let mut updated = write("<p>Updated</p>", "NewGroup");
    updated["expected_modified"] = json!(list(&t.0).unwrap()[0].modified);
    let journal = with_checkout_lock(&t.0, || {
        let journal = design_dir(&t.0, false)?.unwrap().recovery_path()?;
        CRASH_AFTER_DESIGN_RENAME.with(|active| active.set(true));
        let crashed = std::panic::catch_unwind(|| {
            tool_unlocked(&t.0, "pandacode_design_write", &updated, Some("thread-a"))
        });
        assert!(crashed.is_err());
        assert_eq!(
            fs::read_to_string(folder.join("home.html")).unwrap(),
            "<p>Updated</p>"
        );
        assert_ne!(fs::read(folder.join("canvas.json")).unwrap(), old_canvas);
        let journal_data: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        let board = journal_data["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["name"] == "home.html")
            .unwrap();
        assert!(board["published_key"].is_object());
        assert_eq!(board["planned_digest"].as_array().unwrap().len(), 32);
        Ok(journal)
    })
    .unwrap();

    with_checkout_lock(&t.0, || with_recovered_design(&t.0, || Ok(()))).unwrap();
    assert!(!journal.exists());
    assert_eq!(fs::read(folder.join("canvas.json")).unwrap(), old_canvas);
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>Original</p>");
}

#[test]
fn placed_board_update_crash_recovery_rolls_back_html_and_canvas_together() {
    let t = checkout();
    tool_current_for(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home", "html": "<p>Original</p>", "group": "OldGroup", "width": 400}),
        Some("thread-a"),
    )
    .unwrap();
    let folder = t.0.join(DIR);
    let board_path = folder.join("home.html");
    let canvas_path = folder.join("canvas.json");
    let orig_html = fs::read_to_string(&board_path).unwrap();
    let orig_canvas = fs::read_to_string(&canvas_path).unwrap();

    // Simulate a crash mid-transaction after `canvas.json` is updated for the existing board
    // but before `home.html` is updated.
    let updated_canvas = orig_canvas.replace("OldGroup", "NewGroup");
    let updated_html = "<p>Updated</p>";
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let targets = [
            TransactionTarget::replace("canvas.json", updated_canvas.as_bytes()),
            TransactionTarget::replace("home.html", updated_html.as_bytes()),
        ];
        dir.begin_targets_transaction(&targets)?;
        dir.write_atomic("canvas.json", updated_canvas.as_bytes())?;
        dir.recovery_path()
    })
    .unwrap();
    assert!(journal.exists());
    assert_eq!(fs::read_to_string(&canvas_path).unwrap(), updated_canvas);
    assert_eq!(fs::read_to_string(&board_path).unwrap(), orig_html);

    // Next write recovers the transaction and rolls back `canvas.json` so both files stay in sync.
    write(&t.0, "probe", "<p>Probe</p>").unwrap();
    assert!(!journal.exists());
    assert_eq!(fs::read_to_string(&canvas_path).unwrap(), orig_canvas);
    assert_eq!(fs::read_to_string(&board_path).unwrap(), orig_html);

    // Also verify runtime failure on `home.html` during `persist_placed_artboard` update rolls
    // back `canvas.json` atomically.
    #[cfg(unix)]
    {
        let err = with_atomic_write_hook(
            Box::new(|name, published| {
                if name == "home.html" && !published {
                    return Err("Injected update failure".into());
                }
                Ok(())
            }),
            || {
                tool_current_for(
                    &t.0,
                    "pandacode_design_write",
                    &json!({"name": "home", "html": "<p>Updated</p>", "group": "NewGroup"}),
                    Some("thread-a"),
                )
            },
        )
        .unwrap_err();
        assert_eq!(err, "Injected update failure");
        assert_eq!(fs::read_to_string(&canvas_path).unwrap(), orig_canvas);
        assert_eq!(fs::read_to_string(&board_path).unwrap(), orig_html);
    }
}

#[test]
fn recovery_lock_contention_returns_distinct_busy_error() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let held = dir.lock_recovery_state().unwrap();

    let wait = super::transaction::short_recovery_lock_wait();
    let err = dir.lock_recovery_state().unwrap_err();
    drop(wait);
    assert_eq!(
        err,
        "Design board state is busy in another process; try again."
    );
    assert_ne!(err, "Could not access local design recovery state.");

    drop(held);
    assert!(dir.lock_recovery_state().is_ok());
}

#[cfg(unix)]
#[test]
fn recovery_lock_explicitly_unlocks_on_drop_even_with_cloned_fd() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let lock_path = dir.recovery_lock_path().unwrap();
    drop(dir);

    // Capture a duplicated descriptor to the same open file description (simulating a
    // concurrent `fork()` child that inherited the fd across the parent's drop).
    let mut leaked_clone: Option<fs::File> = None;
    with_checkout_write_lock(&t.0, || {
        let held = lock_design_write(&t.0)?;
        leaked_clone = Some(held.try_clone().map_err(|e| e.to_string())?);
        Ok(())
    })
    .unwrap();
    let _leaked = leaked_clone.expect("cloned fd");

    // Because `CheckoutRecoveryLock::drop` calls `File::unlock()` before closing the fd,
    // a competing open can lock immediately even though `_leaked` still holds a dup'd fd.
    let competing = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    assert!(
        competing.try_lock().is_ok(),
        "explicit File::unlock() on CheckoutRecoveryLock drop must release flock despite cloned fd"
    );
    let _ = competing.unlock();
}

#[test]
fn recovery_lock_waits_for_a_holder_in_another_process_with_backoff() {
    use super::transaction::{recovery_lock_retry_delay, RECOVERY_LOCK_WAIT};
    // Far longer than a typical save, far shorter than a stuck process.
    assert_eq!(RECOVERY_LOCK_WAIT, std::time::Duration::from_secs(10));
    assert_eq!(recovery_lock_retry_delay(0).as_millis(), 2);
    assert_eq!(recovery_lock_retry_delay(3).as_millis(), 16);
    assert_eq!(recovery_lock_retry_delay(60).as_millis(), 250);
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let held = dir.lock_recovery_state().unwrap();
    // Released after the old 0.35 s budget: the waiter still gets the lock.
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(900));
        drop(held);
    });
    let started = std::time::Instant::now();
    assert!(dir.lock_recovery_state().is_ok());
    assert!(started.elapsed() >= std::time::Duration::from_millis(800));
    release.join().unwrap();
}
