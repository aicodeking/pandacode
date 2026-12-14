//! Hidden characters, leftover sweeps, provenance framing and quarantine restores.
use super::*;

#[cfg(unix)]
#[test]
fn round_fix_revision_cache_needs_settled_mtime_and_ctime() {
    use std::time::{Duration, SystemTime};
    let now = SystemTime::now();
    let at = |ago: u64| {
        let t = (now - Duration::from_secs(ago))
            .duration_since(UNIX_EPOCH)
            .unwrap();
        (t.as_secs() as i64, i64::from(t.subsec_nanos()))
    };
    let key = |mtime, ctime| FileKey {
        dev: 1,
        ino: 2,
        len: 3,
        mtime,
        ctime,
    };
    assert!(revision_cache::settled_at(&key(at(60), at(60)), now));
    // A backdated mtime with a fresh ctime (an in-place edit) is not settled.
    assert!(!revision_cache::settled_at(&key(at(60), at(0)), now));
    assert!(!revision_cache::settled_at(&key(at(60), at(1)), now));
    assert!(!revision_cache::settled_at(&key(at(0), at(60)), now));
    assert!(!revision_cache::settled_at(&key(at(1), at(1)), now));
    assert!(revision_cache::settled_at(&key(at(3), at(3)), now));
    // Pre-epoch timestamps are long settled.
    assert!(revision_cache::settled_at(&key((-5, 0), (-5, 0)), now));

    // A board whose mtime was backdated is not served from the cache until its ctime
    // settles too.
    let hits = || revision_cache::HITS.with(std::cell::Cell::get);
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    fs::File::options()
        .write(true)
        .open(t.0.join(DIR).join("home.html"))
        .unwrap()
        .set_modified(now - Duration::from_secs(60))
        .unwrap();
    let start = hits();
    list(&t.0).unwrap();
    list(&t.0).unwrap();
    assert_eq!(hits(), start);
}


#[test]
fn blank_separators_fillers_and_joiners_are_hidden_characters_in_every_field() {
    let hidden = [
        '\u{2028}', '\u{2029}', '\u{034F}', '\u{115F}', '\u{1160}', '\u{180B}', '\u{180C}',
        '\u{180D}', '\u{180F}', '\u{2800}', '\u{3164}', '\u{FFA0}',
    ];
    for c in hidden {
        let text = format!("a{c}b");
        // Single-line fields (labels, selectors, token names) and multiline free text
        // (comment bodies, notes) both refuse them; stripping removes them.
        for allow_newlines in [false, true] {
            assert!(
                has_disallowed_invisible(&text, allow_newlines),
                "{:X}",
                c as u32
            );
            assert_eq!(
                strip_disallowed_invisible(&text, allow_newlines),
                ("ab".to_owned(), true)
            );
        }
        let body = Comment {
            text: format!("Line one\n{text}"),
            ..comment("body")
        };
        assert!(check(&body).is_err(), "comment body kept {:X}", c as u32);
        let selector = Comment {
            selector: format!("body > {text}"),
            ..comment("selector")
        };
        assert!(check(&selector).is_err(), "selector kept {:X}", c as u32);
    }
    // Neighbours that render visibly, the emoji joiner and real newlines in free text pass.
    for fine in [
        "\u{180A}",
        "\u{2801}",
        "\u{3165}",
        "\u{FFA1}",
        "👩\u{200D}💻",
    ] {
        assert!(!has_disallowed_invisible(fine, false), "{fine:?}");
    }
    assert!(!has_disallowed_invisible("a\r\nb", true));
}


#[test]
fn windows_staging_files_do_not_count_against_the_entry_budget() {
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    let dir = t.0.join(DIR);
    for _ in 0..MAX_DESIGN_DIR_ENTRIES + 10 {
        fs::write(
            dir.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple())),
            b"x",
        )
        .unwrap();
    }
    let boards = list(&t.0).unwrap();
    assert_eq!(boards.len(), 1);
    assert_eq!(boards[0].name, "home.html");
    // Leaked staging files still cannot make a listing unbounded.
    for _ in MAX_DESIGN_DIR_ENTRIES + 10..4100 {
        fs::write(
            dir.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple())),
            b"x",
        )
        .unwrap();
    }
    assert_eq!(
        list(&t.0).unwrap_err(),
        "Design folder has too many entries."
    );
}


#[cfg(unix)]
#[test]
fn stale_leftovers_are_swept_under_the_lock_and_fresh_ones_kept() {
    let recovery = checkout();
    let _recovery = RecoveryOverride::dir(&recovery.0.join("txns"));
    let t = checkout();
    let outside = checkout();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let folder = t.0.join(DIR);
    let target = outside.0.join("target.html");
    fs::write(&target, "outside").unwrap();
    let private_name = |prefix| format!("{prefix}{}", uuid::Uuid::new_v4().simple());
    let backup = private_name(".backup-");
    let temp = private_name(".tmp-");
    let stage = private_name(".stage-");
    let nonempty_stage = private_name(".stage-");
    let link = private_name(".backup-");
    fs::write(folder.join(&backup), "board").unwrap();
    fs::write(folder.join(&temp), "temp").unwrap();
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let private_dir = |path: &Path| fs::DirBuilder::new().mode(0o700).create(path).unwrap();
    let private_file = |path: &Path, bytes: &[u8]| {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    };
    private_dir(&folder.join(&stage));
    // A staging folder holding only its own regular file is reclaimable.
    private_dir(&folder.join(&nonempty_stage));
    private_file(&folder.join(&nonempty_stage).join("file"), b"keep staged");
    // A link is removed itself; its target is never followed.
    std::os::unix::fs::symlink(&target, folder.join(&link)).unwrap();
    // Not private leftovers.
    let user_names = [
        ".backupx",
        "notes.backup-1",
        ".backup-custom",
        ".tmp-notes",
        ".tmp-00000000000000000000000000000000",
    ];
    for name in user_names {
        fs::write(folder.join(name), "keep").unwrap();
    }
    fs::create_dir(folder.join(".stage-custom")).unwrap();
    fs::write(folder.join(".stage-custom/file"), "keep").unwrap();
    let mut unsafe_stages = Vec::new();
    for kind in [
        "extra",
        "symlink",
        "subdir",
        "hardlink",
        "dir-mode",
        "file-mode",
    ] {
        let name = private_name(".stage-");
        let dir = folder.join(&name);
        private_dir(&dir);
        let file = dir.join("file");
        match kind {
            "extra" => {
                private_file(&file, b"keep");
                fs::write(dir.join("extra"), "keep").unwrap();
            }
            "symlink" => std::os::unix::fs::symlink(&target, &file).unwrap(),
            "subdir" => fs::create_dir(&file).unwrap(),
            "hardlink" => fs::hard_link(&target, &file).unwrap(),
            "dir-mode" | "file-mode" => {
                private_file(&file, b"keep");
                if kind == "dir-mode" {
                    fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).unwrap();
                } else {
                    fs::set_permissions(&file, fs::Permissions::from_mode(0o620)).unwrap();
                }
            }
            _ => unreachable!(),
        }
        unsafe_stages.push((dir, fs::symlink_metadata(&file).unwrap().file_type()));
    }
    let leftovers = [backup, temp, stage, nonempty_stage, link];
    let exists = |name: &str| fs::symlink_metadata(folder.join(name)).is_ok();

    let now = std::time::SystemTime::now();
    let swept = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        // Fresh entries may belong to a write still in flight (in another process).
        assert_eq!(sweep_stale_leftovers(&dir), 0);
        assert_eq!(sweep_leftovers_at(&dir, now + STALE_LEFTOVER_AGE / 2), 0);
        assert!(leftovers.iter().all(|name| exists(name)));
        Ok(sweep_leftovers_at(
            &dir,
            now + STALE_LEFTOVER_AGE + std::time::Duration::from_secs(5),
        ))
    })
    .unwrap();
    assert_eq!(swept, leftovers.len());
    assert!(leftovers.iter().all(|name| !exists(name)));
    for (dir, file_type) in unsafe_stages {
        assert_eq!(
            fs::symlink_metadata(dir.join("file")).unwrap().file_type(),
            file_type
        );
        if dir.join("extra").exists() {
            assert_eq!(fs::read(dir.join("extra")).unwrap(), b"keep");
        }
    }
    assert!(user_names.into_iter().all(exists));
    assert_eq!(
        fs::read(folder.join(".stage-custom/file")).unwrap(),
        b"keep"
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "outside");
    assert_eq!(read(&t.0, "home").unwrap(), "<p>Home</p>");
}


#[cfg(unix)]
#[test]
fn leftover_sweeps_recover_a_folder_past_the_raw_entry_cap() {
    let recovery = checkout();
    let _recovery = RecoveryOverride::dir(&recovery.0.join("txns"));
    let t = checkout();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let folder = t.0.join(DIR);
    for _ in 0..MAX_RAW_DESIGN_DIR_ENTRIES + 8 {
        fs::write(
            folder.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple())),
            "",
        )
        .unwrap();
    }
    assert!(list(&t.0).is_err());
    let later = std::time::SystemTime::now() + STALE_LEFTOVER_AGE * 2;
    with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        // Each sweep is bounded; repeated sweeps take the rest.
        for _ in 0..64 {
            if sweep_leftovers_at(&dir, later) == 0 {
                break;
            }
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(list(&t.0).unwrap().len(), 1);
}


#[test]
fn entry_changed_tells_whether_a_write_published() {
    let t = checkout();
    write(&t.0, "home", "<p>One</p>").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    let before = dir.stat_file("home.html").unwrap();
    assert!(!dir.entry_changed("home.html", before.as_ref()).unwrap());
    dir.write_atomic("home.html", b"<p>Two</p>").unwrap();
    assert!(dir.entry_changed("home.html", before.as_ref()).unwrap());
    assert!(!dir.entry_changed("new.html", None).unwrap());
    dir.write_atomic("new.html", b"<p>New</p>").unwrap();
    assert!(dir.entry_changed("new.html", None).unwrap());
    let created = dir.stat_file("new.html").unwrap();
    dir.unlink_file("new.html").unwrap();
    assert!(dir.entry_changed("new.html", created.as_ref()).unwrap());
}


#[test]
fn delete_without_metadata_changes_still_succeeds_and_flushes() {
    let t = checkout();
    write(&t.0, "loose", "<p>Unplaced</p>").unwrap();
    assert!(!t.0.join(DIR).join("canvas.json").exists());
    assert_eq!(
        with_checkout_lock(&t.0, || delete_unlocked(&t.0, "loose", None)).unwrap(),
        "loose.html"
    );
    assert!(!t.0.join(DIR).join("loose.html").exists());
    assert!(!t.0.join(DIR).join("comments.json").exists());
}


#[test]
fn artboard_and_resolve_tools_frame_checkout_provenance() {
    let t = checkout();
    let written = tool_current(
        &t.0,
        "pandacode_design_write",
        &json!({
            "name": "home",
            "html": "<meta name=\"artboard-width\" content=\"1280\"><main><h1>Hello</h1></main>",
            "group": "Marketing"
        }),
    )
    .unwrap();
    assert_eq!(written["source"], "checkout");
    assert_eq!(written["note"], ARTBOARD_PROVENANCE_NOTE);

    let patched = tool_current(
        &t.0,
        "pandacode_design_patch",
        &json!({
            "name": "home",
            "operations": [{"action": "replace", "find": "Hello", "value": "Updated"}]
        }),
    )
    .unwrap();
    assert_eq!(patched["source"], "checkout");
    assert_eq!(patched["note"], ARTBOARD_PROVENANCE_NOTE);

    let audited = tool(
        &t.0,
        "pandacode_design_inspect",
        &json!({"name": "home", "mode": "audit"}),
    )
    .unwrap();
    assert_eq!(audited["source"], "checkout");
    assert_eq!(audited["note"], ARTBOARD_PROVENANCE_NOTE);

    save_comments(&t.0, &[comment("c1")]).unwrap();
    let resolved = tool(
        &t.0,
        "pandacode_design_resolve",
        &json!({"id": "c1", "note": "Fixed heading"}),
    )
    .unwrap();
    assert_eq!(resolved["resolved"]["id"], "c1");
    assert_eq!(resolved["source"], "checkout");
    assert_eq!(resolved["note"], COMMENTS_PROVENANCE_NOTE);
}


#[test]
#[cfg(unix)]
fn failed_resets_restore_corrupt_files_after_publication() {
    let t = checkout();
    let dir = t.0.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    for (name, backup, size) in [
        ("canvas.json", CANVAS_BACKUP, MAX_CANVAS_BACKUP as usize + 1),
        (COMMENTS, COMMENTS_BACKUP, MAX_COMMENTS_FILE as usize + 1),
    ] {
        let damaged = vec![b'x'; size];
        let live = dir.join(name);
        fs::write(&live, &damaged).unwrap();
        let modified = fs::metadata(&live).unwrap().modified().unwrap();
        let observed = live.clone();
        let result = with_atomic_write_hook(
            Box::new(move |file, published| {
                if file == name && published {
                    assert_ne!(fs::metadata(&observed).unwrap().len(), size as u64);
                    return Err("Injected failure after publication".into());
                }
                Ok(())
            }),
            || match name {
                "canvas.json" => {
                    let revision = canvas_read(&t.0).unwrap().modified;
                    with_checkout_lock(&t.0, || {
                        canvas_save_checked(&t.0, &CanvasState::default(), revision)
                            .map(|saved| saved.warning)
                    })
                }
                _ => {
                    let revision = comments_revision(&t.0).unwrap();
                    with_checkout_lock(&t.0, || save_comments_checked(&t.0, &[], Some(revision)))
                }
            },
        );
        assert_eq!(result.unwrap_err(), "Injected failure after publication");
        assert_eq!(fs::read(&live).unwrap(), damaged);
        assert_eq!(fs::metadata(&live).unwrap().modified().unwrap(), modified);
        assert!(!dir.join(backup).exists());
    }
}


#[test]
fn unicode_default_ignorable_ranges_include_reserved_code_points() {
    for hidden in [
        '\u{17B4}',
        '\u{17B5}',
        '\u{2065}',
        '\u{FFF0}',
        '\u{FFF8}',
        '\u{E0080}',
        '\u{E00FF}',
        '\u{E01F0}',
        '\u{E0FFF}',
    ] {
        assert!(
            disallowed_invisible(hidden, true),
            "U+{:04X}",
            hidden as u32
        );
    }
    assert!(!has_disallowed_invisible("🧑‍💻", false));
}


#[test]
fn zero_width_joiners_require_pictographs_on_both_sides() {
    for input in [
        "\u{200D}",
        "a\u{200D}b",
        "👨\u{200D}a",
        "👨\u{200D}\u{200D}👩",
    ] {
        assert!(has_disallowed_invisible(input, true), "{input:?}");
        assert_eq!(
            strip_disallowed_invisible(input, true),
            (input.replace('\u{200D}', ""), true)
        );
    }
    for input in ["👨‍👩‍👧‍👦", "👩‍💻", "❤‍🔥"] {
        assert!(!has_disallowed_invisible(input, false), "{input:?}");
        assert_eq!(
            strip_disallowed_invisible(input, false),
            (input.into(), false)
        );
    }
    // A neighbor stripped by the same filter cannot justify keeping the joiner.
    assert_eq!(
        strip_disallowed_invisible("a\u{2065}\u{200D}👩", true),
        ("a👩".into(), true)
    );
}


#[test]
fn emoji_join_neighbors_exclude_ordinary_characters() {
    for text in ["⁀\u{200d}⁀", "　\u{200d}　", "あ\u{200d}あ", "©\u{200d}あ"] {
        assert!(has_disallowed_invisible(text, false), "{text:?}");
    }
    for text in [
        "©\u{200d}®",
        "👩\u{200d}💻",
        "🇺\u{200d}🇸",
        "🏻\u{200d}\u{20e3}",
    ] {
        assert!(!has_disallowed_invisible(text, false), "{text:?}");
    }
}

/// The emoji and joining-script tables come from shared/design-hidden-text.json, which
/// Studio and the benchmark read too (tests/design-hidden-text.test.mjs).
#[test]
fn hidden_text_tables_load_from_the_shared_file_sorted_and_disjoint() {
    let tables = &*HIDDEN_TEXT;
    assert_eq!(tables.emoji_join_neighbors.len(), 156);
    assert_eq!(tables.joiner_scripts.len(), 13);
    for (name, ranges, gap) in [
        ("emojiJoinNeighbors", &tables.emoji_join_neighbors, 1),
        ("joinerScripts", &tables.joiner_scripts, 0),
    ] {
        for (index, &(first, last)) in ranges.iter().enumerate() {
            assert!(first <= last && last <= 0x10FFFF, "{name}[{index}]");
            if index > 0 {
                assert!(ranges[index - 1].1 + gap < first, "{name}[{index}] follows the previous range");
            }
        }
    }
    for &(first, last) in &tables.emoji_join_neighbors {
        for scalar in [first, last] {
            let c = char::from_u32(scalar).unwrap();
            assert!(is_emoji_join_neighbor(c), "U+{scalar:04X}");
        }
    }
    assert!(joining_letter('\u{0628}') && !joining_letter('a'));
}


#[test]
fn list_tool_frames_checkout_provenance() {
    let t = checkout();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let result = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(result["source"], "checkout");
    assert_eq!(result["note"], SYSTEM_PROVENANCE_NOTE);
}


#[test]
fn quarantine_abort_restores_earlier_metadata_targets() {
    let t = checkout();
    let folder = t.0.join(DIR);
    fs::create_dir_all(&folder).unwrap();
    let tokens_path = folder.join("tokens.json");
    let rules_path = folder.join("system.md");

    let oversized_len = 8 * 1024 * 1024 + 1;
    fs::write(&tokens_path, vec![b'a'; oversized_len]).unwrap();
    fs::write(&rules_path, vec![b'b'; oversized_len]).unwrap();
    #[cfg(unix)]
    let orig_tokens_id = {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(&tokens_path).unwrap();
        (meta.dev(), meta.ino())
    };

    with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let transaction = dir.prepare_transaction(&[
            ("tokens.json", "{\"name\":\"New\"}\n"),
            ("system.md", "New rules"),
        ])?;
        dir.persist_transaction(&transaction)?;

        // Externally mutate `system.md` after snapshot so preflight fails on the second target
        // right after `tokens.json` has already been moved to `.quarantine-*`.
        fs::write(&rules_path, "External rules edit").unwrap();

        let err = dir
            .quarantine_metadata_targets(&transaction)
            .expect_err("second target preflight should fail");
        assert!(
            err.contains("system.md changed before the transaction could begin."),
            "{err}"
        );

        // `tokens.json` must already be restored to its live path immediately by
        // `quarantine_metadata_targets` before returning the error.
        let tokens_meta = fs::symlink_metadata(&tokens_path).unwrap();
        assert_eq!(tokens_meta.len(), oversized_len as u64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!((tokens_meta.dev(), tokens_meta.ino()), orig_tokens_id);
        }
        assert_eq!(
            fs::read_to_string(&rules_path).unwrap(),
            "External rules edit"
        );
        let has_quarantine = fs::read_dir(&folder).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".quarantine-")
        });
        assert!(!has_quarantine, "quarantine leftover after abort");

        // Completing `rollback_failed_write` forgets the journal cleanly without clobbering.
        let final_err = dir.rollback_failed_write(&transaction, err);
        assert!(!final_err.contains("rollback failed"), "{final_err}");
        assert!(!dir.recovery_path()?.exists());
        Ok(())
    })
    .unwrap();
}


#[test]
fn sibling_external_mutation_still_restores_stranded_quarantines() {
    let t = checkout();
    system_save(&t.0, DesignTokens::default(), "Initial rules").unwrap();
    let folder = t.0.join(DIR);
    let tokens_path = folder.join("tokens.json");
    let rules_path = folder.join("system.md");
    let oversized_len = 8 * 1024 * 1024 + 1;
    let has_quarantine = || {
        fs::read_dir(&folder).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".quarantine-")
        })
    };

    // 1. Crash recovery (`recover_transaction`): `tokens.json` is quarantined (live path absent)
    //    while `system.md` was externally mutated into a third state.
    fs::write(&tokens_path, vec![b'q'; oversized_len]).unwrap();
    #[cfg(unix)]
    let orig_tokens_id = {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(&tokens_path).unwrap();
        (meta.dev(), meta.ino())
    };
    let journal = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        dir.begin_transaction(&[
            ("tokens.json", "{\"name\":\"Planned\"}\n"),
            ("system.md", "Planned rules"),
        ])?;
        dir.recovery_path()
    })
    .unwrap();
    assert!(!tokens_path.exists());
    assert!(has_quarantine());
    fs::write(&rules_path, "External crash-window edit").unwrap();

    // Next write invokes `recover_transaction()`.
    write(&t.0, "probe", "<p/>").unwrap();
    assert!(!journal.exists());
    assert!(!has_quarantine());
    let restored_meta = fs::symlink_metadata(&tokens_path).unwrap();
    assert_eq!(restored_meta.len(), oversized_len as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!((restored_meta.dev(), restored_meta.ino()), orig_tokens_id);
    }
    assert_eq!(
        fs::read_to_string(&rules_path).unwrap(),
        "External crash-window edit"
    );

    // 2. Failed write (`rollback_failed_write`): `tokens.json` is quarantined and `system.md`
    //    is externally mutated before the writer fails.
    let err = with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        let transaction = dir.begin_transaction(&[
            ("tokens.json", "{\"name\":\"Planned2\"}\n"),
            ("system.md", "Planned rules 2"),
        ])?;
        assert!(!tokens_path.exists());
        fs::write(&rules_path, "External mid-write edit").unwrap();
        dir.run_transaction(transaction, || Err("Injected failure".into()))
    })
    .unwrap_err();
    assert!(err.contains("Injected failure"), "{err}");
    assert!(!err.contains("rollback failed"), "{err}");
    assert!(!journal.exists());
    assert!(!has_quarantine());
    let restored_meta = fs::symlink_metadata(&tokens_path).unwrap();
    assert_eq!(restored_meta.len(), oversized_len as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!((restored_meta.dev(), restored_meta.ino()), orig_tokens_id);
    }
    assert_eq!(
        fs::read_to_string(&rules_path).unwrap(),
        "External mid-write edit"
    );
}


#[test]
fn checkout_path_validation_rejects_relative_and_parent_traversal() {
    let t = checkout();
    for rejected in [
        PathBuf::from("relative/checkout"),
        PathBuf::from("./relative"),
        PathBuf::from("../escape"),
        t.0.join("junction").join(".."),
        t.0.join("..").join("sibling"),
    ] {
        assert_eq!(
            validate_checkout_path(&rejected).unwrap_err(),
            "Checkout is unavailable.",
            "{rejected:?}"
        );
        assert_eq!(
            open_checkout_dir_if_present(&rejected).err().as_deref(),
            Some("Checkout is unavailable."),
            "{rejected:?}"
        );
    }
    assert!(validate_checkout_path(&t.0).is_ok());
    assert!(open_checkout_dir_if_present(&t.0).unwrap().is_some());
}
