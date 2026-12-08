//! `design-changed` events from desktop saves, and the agent-facing argument errors.
use super::*;

#[test]
fn studio_saves_emit_design_changed_with_origin_and_kind() {
    assert_eq!(
        studio_changed_payload("p1", Some("t1"), None, ChangeKind::Comments),
        json!({"projectId":"p1","sessionId":"t1","origin":"studio","kind":"comments"})
    );
    assert_eq!(
        studio_changed_payload("p1", None, Some("home.html"), ChangeKind::Board),
        json!({"projectId":"p1","sessionId":null,"board":"home.html","origin":"studio","kind":"board"})
    );
    assert_eq!(
        studio_changed_payload("p1", None, None, ChangeKind::Canvas)["kind"],
        "canvas"
    );
    assert_eq!(
        studio_changed_payload("p1", None, None, ChangeKind::System)["kind"],
        "system"
    );
    // Every desktop mutation command emits after it commits.
    let source = include_str!("../ipc.rs");
    for (command, kind) in [
        ("design_save_comments", "ChangeKind::Comments"),
        ("design_write", "ChangeKind::Board"),
        ("design_delete", "ChangeKind::Board"),
        ("design_system_save", "ChangeKind::System"),
        ("design_system_extract", "ChangeKind::System"),
        ("design_canvas_save", "ChangeKind::Canvas"),
        ("design_canvas_repack", "ChangeKind::Canvas"),
    ] {
        let body = source
            .split(&format!("pub async fn {command}("))
            .nth(1)
            .unwrap_or_else(|| panic!("{command} is missing"))
            .split("#[tauri::command]")
            .next()
            .unwrap();
        assert!(body.contains(kind), "{command} must emit {kind}");
    }
    // A repack that moved nothing wrote nothing, so it stays quiet.
    let repacked = |moved: Vec<String>| CanvasRepackResult {
        modified: 1,
        moved,
        boards: BTreeMap::new(),
        warning: None,
    };
    assert!(!should_emit_repack_changed(&repacked(Vec::new())));
    assert!(should_emit_repack_changed(&repacked(vec![
        "home.html".into()
    ])));
}

#[test]
fn studio_rename_emits_both_filenames_after_committing() {
    use super::super::ipc::rename_changed_payload;

    let body = include_str!("../ipc.rs")
        .split("pub async fn design_rename(")
        .nth(1)
        .unwrap()
        .split("#[tauri::command]")
        .next()
        .unwrap();
    let (_, after_commit) = body.split_once(".await?;").unwrap();
    assert!(after_commit.contains(
        "rename_changed_payload(&project_id, session_id.as_deref(), &old_name, &saved.name)"
    ));
    for (old_name, new_name) in [
        ("Hero.html", "landing.html"),
        ("landing.html", "Hero.html"),
        ("Hero.html", "landing.html"),
    ] {
        assert_eq!(
            rename_changed_payload("p1", Some("t1"), old_name, new_name),
            json!({
                "projectId": "p1", "sessionId": "t1", "board": new_name,
                "oldName": old_name, "origin": "studio", "kind": "board"
            })
        );
    }
}

#[test]
fn unknown_design_tool_arguments_name_the_key() {
    let error = validate(
        "pandacode_design_system",
        &json!({"action":"write","systemModified":1}),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "Invalid argument: systemModified is not a parameter of pandacode_design_system."
    );
    let error = validate(
        "pandacode_design_write",
        &json!({"name":"home","html":"<p/>","colour":"red"}),
    )
    .unwrap_err();
    assert!(error.contains("colour"), "{error}");
    // The camelCase alias of expected_modified stays accepted.
    validate(
        "pandacode_design_system",
        &json!({"action":"write","expectedModified":1}),
    )
    .unwrap();
}

#[test]
fn studio_prompt_names_the_real_system_revision_argument() {
    assert!(!STUDIO_INSTRUCTIONS.contains("takes systemModified"));
    assert!(!STUDIO_INSTRUCTIONS.contains("systemModified that pandacode_design_system read"));
    assert!(STUDIO_INSTRUCTIONS.contains(
        "`modified` from the system read (pandacode_design_system read), or `systemModified` from the list"
    ));
}

/// Breaks every disk read a post-write audit could make: the board and `system.md`
/// become links out of the design folder, which reads refuse. Runs under the tool's
/// checkout lock, so it touches the files directly; [`assert_audit_reads_fail`] checks it.
#[cfg(unix)]
fn break_audit_reads(root: &Path, board: &str) {
    let dir = root.join(DIR);
    let outside = root.join("outside");
    fs::write(&outside, "elsewhere").unwrap();
    for name in [board, "system.md"] {
        let _ = fs::remove_file(dir.join(name));
        std::os::unix::fs::symlink(&outside, dir.join(name)).unwrap();
    }
}

/// The re-reads the audit used to make fail, so the tool's success is not by chance.
#[cfg(unix)]
fn assert_audit_reads_fail(root: &Path, board: &str) {
    assert!(read(root, board).is_err());
    assert!(system_read(root).is_err());
}

#[cfg(unix)]
#[test]
fn a_failed_post_write_audit_read_still_reports_the_saved_board() {
    let root = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root.0).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "auto")
        .unwrap();
    let checkout = || task_root_from(&store, &task.id, true).unwrap();
    let expected = json!({"projectId": project.id, "sessionId": task.id, "board": "home.html", "kind": "board"});
    let path = root.0.clone();
    set_after_tool_publication(move || break_audit_reads(&path, "home.html"));
    let (written, payload) = run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p id=\"t\" style=\"color:#123456\">Home</p>"}),
    )
    .expect("a saved board is reported as saved");
    assert_audit_reads_fail(&root.0, "home.html");
    assert_eq!(written["saved"]["name"], "home.html");
    assert_eq!(written["audit"]["hardcodedColors"], 1, "{written}");
    assert!(should_emit_agent_changed("pandacode_design_write", &written));
    assert_eq!(payload, expected);

    // Restore a readable board, then break the reads again after a patch publishes.
    let dir = root.0.join(DIR);
    fs::remove_file(dir.join("home.html")).unwrap();
    fs::remove_file(dir.join("system.md")).unwrap();
    fs::write(dir.join("home.html"), "<p id=\"t\">Home</p>").unwrap();
    let revision = list(&root.0).unwrap()[0].modified;
    let path = root.0.clone();
    set_after_tool_publication(move || break_audit_reads(&path, "home.html"));
    let (patched, payload) = run_agent_tool(
        checkout(),
        &task.id,
        "pandacode_design_patch",
        &json!({"name":"home","operations":[{"action":"set_text","selector":"#t","value":"Patched"}],"expected_modified":revision}),
    )
    .expect("a patched board is reported as saved");
    assert_audit_reads_fail(&root.0, "home.html");
    assert_eq!(patched["saved"]["name"], "home.html");
    assert!(patched["audit"]["score"].is_number(), "{patched}");
    assert!(should_emit_agent_changed("pandacode_design_patch", &patched));
    assert_eq!(payload, expected);
}
