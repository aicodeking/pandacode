//! Board routing and revisions: missing boards, stored spellings, widths, redaction and the revision cache.
use super::*;

#[test]
fn expected_revision_on_a_missing_board_explains_how_to_create_it() {
    let t = checkout();
    for error in [
        write_ui(&t.0, "missing", "x", Some(0)).unwrap_err(),
        tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"missing","html":"<p>x</p>","expected_modified":0}),
        )
        .unwrap_err(),
    ] {
        assert!(error.starts_with("Artboard conflict:"), "{error}");
        assert!(error.contains("does not exist yet"), "{error}");
        assert!(error.contains("Omit expected_modified"), "{error}");
    }
    assert!(list(&t.0).unwrap().is_empty());
}


#[test]
fn design_checkout_releases_the_store_lock_before_probing_the_disk() {
    let root = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root.0).unwrap();
    let cloud = store
        .create_session(&project.id, "codex", "m", "auto")
        .unwrap();
    store.set_cloud_json_for_test(&cloud.id, "{}");
    let state = AppState {
        store: Arc::new(Mutex::new(store)),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let stored = state.design_checkout(&project.id, None).unwrap();
    // The guard is gone once the stored checkout is returned.
    assert!(state.store.try_lock().is_ok());
    {
        // Probing the disk needs no Store access: it succeeds while another caller holds it.
        let _held = state.store.lock().unwrap();
        assert_eq!(stored.resolve().unwrap(), root.0);
        fs::rename(&root.0, root.0.with_extension("moved")).unwrap();
        assert_eq!(
            stored.resolve().unwrap_err(),
            "Project folder is unavailable."
        );
        fs::rename(root.0.with_extension("moved"), &root.0).unwrap();
    }
    // Store-side checks still run under the lock.
    assert!(state
        .design_checkout(&project.id, Some(&cloud.id))
        .unwrap_err()
        .contains("cloud"));
    assert!(state.design_checkout("missing", None).is_err());
}


#[test]
fn revision_write_requires_the_exact_stored_filename() {
    let t = checkout();
    write(&t.0, "Home", "<p>Sibling</p>").unwrap();
    let revision = read_snapshot(&t.0, "Home.html").unwrap().modified;
    let dir = t.0.join(DIR);
    // A case-only rename preserves the revision but removes the exact stored spelling.
    fs::rename(dir.join("Home.html"), dir.join("intermediate.html")).unwrap();
    fs::rename(dir.join("intermediate.html"), dir.join("home.html")).unwrap();
    assert_eq!(read_snapshot(&t.0, "home.html").unwrap().modified, revision);
    let error = with_checkout_lock(&t.0, || {
        write_ui_checked_unlocked(
            &t.0,
            "Home.html",
            "<p>Overwrite</p>",
            Some(revision),
            None,
            None,
            None,
            None,
        )
    })
    .unwrap_err();
    assert!(error.contains("does not exist"), "{error}");
    for (tool_name, args) in [
        (
            "pandacode_design_write",
            json!({"name": "Home.html", "html": "new", "expected_modified": revision}),
        ),
        (
            "pandacode_design_patch",
            json!({"name": "Home.html", "operations": [{"action": "replace", "find": "Sibling", "value": "new"}], "expected_modified": revision}),
        ),
    ] {
        let error = tool(&t.0, tool_name, &args).unwrap_err();
        assert!(error.contains("does not exist"), "{error}");
    }
    assert_eq!(read(&t.0, "home.html").unwrap(), "<p>Sibling</p>");
}


#[test]
fn delete_requires_the_stored_spelling_and_accepts_a_stem() {
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    write(&t.0, "keep", "<p/>").unwrap();
    assert_eq!(
        with_checkout_lock(&t.0, || delete_unlocked(&t.0, "home", None)).unwrap(),
        "home.html"
    );
    assert!(!t.0.join(DIR).join("home.html").exists());
    assert!(!canvas_read(&t.0).unwrap().boards.contains_key("home.html"));
    delete(&t.0, "keep.html").unwrap();
    assert!(list(&t.0).unwrap().is_empty());
    assert!(delete(&t.0, "home")
        .unwrap_err()
        .contains("No artboard named home.html"));
}


#[test]
fn design_write_names_an_invalid_width_or_group() {
    let t = checkout();
    for width in [0, 199, 3841, 100_000] {
        let error = tool(
            &t.0,
            "pandacode_design_write",
            &json!({"name":"home","html":"<p/>","width":width}),
        )
        .unwrap_err();
        assert_eq!(error, "width must be between 200 and 3840.", "{width}");
    }
    let error = tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>","group":"g".repeat(101)}),
    )
    .unwrap_err();
    assert!(
        error.starts_with("group name is too long or invalid"),
        "{error}"
    );
    assert!(!t.0.join(DIR).join("home.html").exists());
    let saved = tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>","width":200,"group":"g".repeat(100)}),
    )
    .unwrap();
    assert_eq!(saved["saved"]["placement"]["width"], 200.0);
}


#[test]
fn design_list_redacts_other_threads_session_ids() {
    let t = checkout();
    let foreign = "0b8f6c1e-3f4a-4c2d-9a7e-5d1f2b3c4d5e";
    let own = "d5333df6-90da-4a51-a229-000000000001";
    for (name, session) in [("theirs", foreign), ("mine", own)] {
        tool_for_session(
            &t.0,
            "pandacode_design_write",
            &json!({"name":name,"html":"<p/>"}),
            Some(session),
        )
        .unwrap();
    }
    write(&t.0, "loose", "<p/>").unwrap();
    let listed = tool_for_session(&t.0, "pandacode_design_list", &json!({}), Some(own)).unwrap();
    let boards = &listed["canvas"]["boards"];
    assert_eq!(boards["theirs.html"]["sessionId"], "other");
    assert_eq!(boards["mine.html"]["sessionId"], own);
    assert!(boards["loose.html"].get("sessionId").is_none());
    assert!(!listed.to_string().contains(foreign), "{listed}");
    // A threadless caller sees every owner redacted; the stored canvas is unchanged.
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(
        listed["canvas"]["boards"]["mine.html"]["sessionId"],
        "other"
    );
    assert_eq!(
        canvas_read(&t.0).unwrap().boards["theirs.html"]
            .session_id
            .as_deref(),
        Some(foreign)
    );
}


#[test]
fn staging_directories_do_not_count_against_the_entry_budget() {
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    let dir = t.0.join(DIR);
    for _ in 0..MAX_DESIGN_DIR_ENTRIES + 10 {
        fs::create_dir(dir.join(format!(".stage-{}", uuid::Uuid::new_v4().simple()))).unwrap();
    }
    let boards = list(&t.0).unwrap();
    assert_eq!(boards.len(), 1);
    assert_eq!(boards[0].name, "home.html");
    // Leaked staging directories still cannot make a listing unbounded.
    for _ in MAX_DESIGN_DIR_ENTRIES + 10..4100 {
        fs::create_dir(dir.join(format!(".stage-{}", uuid::Uuid::new_v4().simple()))).unwrap();
    }
    assert_eq!(
        list(&t.0).unwrap_err(),
        "Design folder has too many entries."
    );
}


#[test]
fn design_list_serves_settled_boards_from_the_revision_cache() {
    use std::time::{Duration, SystemTime};
    let hits = || revision_cache::HITS.with(std::cell::Cell::get);
    let t = checkout();
    write(&t.0, "settled", "<p>Before</p>").unwrap();
    let settled_path = t.0.join(DIR).join("settled.html");
    let past = SystemTime::now() - Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&settled_path)
        .unwrap()
        .set_modified(past)
        .unwrap();
    // Backdating the mtime moved the ctime to now; the board is settled only once the
    // ctime is past the racy window too.
    std::thread::sleep(Duration::from_millis(2100));
    write(&t.0, "fresh", "<p>Fresh</p>").unwrap();
    let first = list(&t.0).unwrap();
    let start = hits();
    let second = list(&t.0).unwrap();
    // Only the settled board is served without a read; revisions are identical.
    assert_eq!(hits(), start + 1);
    assert_eq!(first, second);
    assert_eq!(second[1].name, "settled.html");
    assert_eq!(second[1].size, "<p>Before</p>".len() as u64);
    let third = list(&t.0).unwrap();
    assert_eq!(hits(), start + 2);
    assert_eq!(third, second);

    // A same-length edit with the old mtime restored still gets a new revision.
    replace_preserving_mtime(&settled_path, "Before", "Edited");
    let edited = list(&t.0).unwrap();
    assert_eq!(hits(), start + 2);
    assert_ne!(edited[1].modified, second[1].modified);
    assert_eq!(
        edited[1].modified,
        read_snapshot(&t.0, "settled").unwrap().modified
    );
    // A freshly written board is always hashed again.
    let rewritten = write(&t.0, "fresh", "<p>Fresh2</p>").unwrap();
    let listed = list(&t.0).unwrap();
    assert_eq!(listed[0].modified, rewritten.modified);
    assert_ne!(listed[0].modified, second[0].modified);
}
