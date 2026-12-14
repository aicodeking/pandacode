//! Automatic placement flags and repack, the read-only worker catalog, and recovery lock
//! pruning.
use super::*;

fn agent_write(root: &Path, name: &str, html: &str) {
    let args = json!({"name": name, "html": html});
    tool(root, "pandacode_design_write", &args).unwrap();
}

fn measured(heights: &[(&str, f64)]) -> MeasuredHeights {
    MeasuredHeights(
        heights
            .iter()
            .map(|(name, height)| ((*name).to_owned(), *height))
            .collect(),
    )
}

fn stored_canvas(root: &Path) -> Value {
    let text = fs::read_to_string(root.join(DIR).join("canvas.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn automatic_placements_are_stored_as_auto() {
    let t = checkout();
    agent_write(&t.0, "home", "<main>Home</main>");
    assert!(canvas_read(&t.0).unwrap().boards["home.html"].auto);
    assert_eq!(stored_canvas(&t.0)["boards"]["home.html"]["auto"], true);

    // A move clears it; a theme change does not.
    agent_write(&t.0, "about", "<main>About</main>");
    let updates = serde_json::from_value(json!({
        "home.html": {"x": 40, "y": 50},
        "about.html": {"theme": "dark"}
    }))
    .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert!(!canvas.boards["home.html"].auto);
    assert!(canvas.boards["about.html"].auto);
    // `auto` is omitted from canvas.json when false.
    assert!(stored_canvas(&t.0)["boards"]["home.html"]
        .get("auto")
        .is_none());

    // An agent resize clears it too.
    let args = json!({"name": "about", "html": "<main>About</main>", "width": 800});
    tool_current(&t.0, "pandacode_design_write", &args).unwrap();
    assert!(!canvas_read(&t.0).unwrap().boards["about.html"].auto);
}

#[test]
fn a_malformed_auto_flag_is_repaired_to_false() {
    let parsed = parse_canvas(br#"{"boards":{"home.html":{"x":1,"y":2,"auto":"yes"}}}"#).unwrap();
    assert!(!parsed.boards["home.html"].auto);
    assert!(parsed.warning.unwrap().contains("Repaired 1"));
    let parsed = parse_canvas(br#"{"boards":{"home.html":{"x":1,"y":2,"auto":true}}}"#).unwrap();
    assert!(parsed.boards["home.html"].auto);
    assert!(parsed.warning.is_none());
}

#[test]
fn repack_reflows_auto_boards_by_measured_height() {
    let t = checkout();
    for i in 1..=6 {
        agent_write(&t.0, &format!("b{i}"), "<main>Board</main>");
    }
    let step = 1280.0 + PLACEMENT_GAP;
    let row = UNDECLARED_HEIGHT + BOARD_HEADER + PLACEMENT_GAP;
    assert_eq!(placed_at(&t.0, "b5.html"), (0.0, row));

    let heights = measured(&[
        ("b1.html", 300.0),
        ("b2.html", 2000.0),
        ("b3.html", 500.0),
        ("b4.html", 700.0),
        ("b5.html", 400.0),
    ]);
    // The canvas revision is required, as for any canvas save.
    assert!(canvas_repack(&t.0, &heights, None)
        .unwrap_err()
        .contains("Canvas changed"));
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    let repacked = canvas_repack(&t.0, &heights, Some(revision)).unwrap();
    let second = 2000.0 + BOARD_HEADER + PLACEMENT_GAP;
    assert_eq!(repacked.moved, ["b5.html", "b6.html"]);
    assert_eq!(placed_at(&t.0, "b4.html"), (3.0 * step, 0.0));
    assert_eq!(placed_at(&t.0, "b5.html"), (0.0, second));
    assert_eq!(placed_at(&t.0, "b6.html"), (step, second));
    assert_eq!(repacked.boards["b6.html"].y, second);
    assert_eq!(
        repacked.modified,
        canvas_read(&t.0).unwrap().modified.unwrap()
    );
    assert!(repacked.boards.values().all(|placement| placement.auto));

    // A stale revision is refused; nothing moves.
    assert!(canvas_repack(&t.0, &heights, Some(revision))
        .unwrap_err()
        .contains("Canvas changed"));
    // Repacking again with the same heights changes nothing.
    let revision = repacked.modified;
    let again = canvas_repack(&t.0, &heights, Some(revision)).unwrap();
    assert!(again.moved.is_empty());
    assert_eq!(again.modified, revision);
}

#[test]
fn repack_leaves_boards_the_user_placed_and_flows_around_them() {
    let t = checkout();
    for i in 1..=4 {
        agent_write(&t.0, &format!("b{i}"), "<main>Board</main>");
    }
    // The user drags b2 to the far right of the first row.
    let updates = serde_json::from_value(json!({"b2.html": {"x": 2760, "y": 0}})).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    let heights = measured(&[("b1.html", 600.0), ("b2.html", 600.0)]);
    let repacked = canvas_repack(&t.0, &heights, Some(revision)).unwrap();
    let step = 1280.0 + PLACEMENT_GAP;
    assert_eq!(placed_at(&t.0, "b2.html"), (2760.0, 0.0));
    assert!(!repacked.boards["b2.html"].auto);
    // b1 and b3 keep the row; b4 would land on b2, so it moves right past it.
    assert_eq!(placed_at(&t.0, "b1.html"), (0.0, 0.0));
    assert_eq!(placed_at(&t.0, "b3.html"), (step, 0.0));
    assert_eq!(placed_at(&t.0, "b4.html"), (2760.0 + step, 0.0));
}

#[test]
fn a_new_auto_board_lands_where_a_repack_would_put_it() {
    let t = checkout();
    for i in 1..=2 {
        agent_write(&t.0, &format!("b{i}"), "<main>Board</main>");
    }
    // The user drags b2 far down the canvas.
    let updates = serde_json::from_value(json!({"b2.html": {"x": 0, "y": 9000}})).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    agent_write(&t.0, "b3", "<main>Board</main>");
    let step = 1280.0 + PLACEMENT_GAP;
    // Flowed after b1 in the first row, not beside the dragged board.
    assert_eq!(placed_at(&t.0, "b3.html"), (step, 0.0));
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    let repacked = canvas_repack(&t.0, &measured(&[]), Some(revision)).unwrap();
    assert!(repacked.moved.is_empty(), "{:?}", repacked.moved);
    assert_eq!(placed_at(&t.0, "b3.html"), (step, 0.0));

    // A fixed board in the way is dodged exactly as the repack dodges it.
    let updates = serde_json::from_value(json!({"b2.html": {"x": 2 * 1380, "y": 0}})).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    agent_write(&t.0, "b4", "<main>Board</main>");
    let placed = placed_at(&t.0, "b4.html");
    assert_eq!(placed, (2.0 * step + step, 0.0));
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    let repacked = canvas_repack(&t.0, &measured(&[]), Some(revision)).unwrap();
    assert!(repacked.moved.is_empty(), "{:?}", repacked.moved);
    assert_eq!(placed_at(&t.0, "b4.html"), placed);
}

#[test]
fn a_duplicate_is_fixed_beside_its_source_and_a_repack_leaves_it_there() {
    let t = checkout();
    for i in 1..=3 {
        agent_write(&t.0, &format!("b{i}"), "<main>Board</main>");
    }
    // The user drags b2 away and duplicates it from the Studio (`placeNear` names the
    // stored board file, as the Studio's board list does).
    let updates = serde_json::from_value(json!({
        "b2.html": {"x": 5000, "y": 5000, "group": "Screens", "theme": "dark"}
    }))
    .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    write_ui_checked(
        &t.0,
        "b2-copy",
        "<main>Copy</main>",
        None,
        Some(true),
        Some(true),
        Some("b2.html"),
    )
    .unwrap();
    let beside = (5000.0 + 1280.0 + PLACEMENT_GAP, 5000.0);
    let canvas = canvas_read(&t.0).unwrap();
    let copy = &canvas.boards["b2-copy.html"];
    assert_eq!((copy.x, copy.y), beside);
    assert_eq!(copy.group.as_deref(), Some("Screens"));
    assert_eq!(copy.theme, Some(BoardTheme::Dark));
    // Beside its source on purpose: fixed like a board with an explicit width, never a
    // slot of the automatic flow.
    assert!(!copy.auto);
    assert!(stored_canvas(&t.0)["boards"]["b2-copy.html"]
        .get("auto")
        .is_none());

    // The repack re-flows the automatic boards and leaves the copy beside its source.
    let revision = canvas.modified.unwrap();
    let repacked = canvas_repack(&t.0, &measured(&[("b1.html", 600.0)]), Some(revision)).unwrap();
    assert_eq!(repacked.moved, ["b3.html"]);
    assert_eq!(placed_at(&t.0, "b2-copy.html"), beside);
    assert!(!repacked.boards["b2-copy.html"].auto);
    // The automatic boards flow as if the copy were not there: b3 takes the slot after
    // b1 that b2 left, and nothing is pushed aside for the copy.
    let step = 1280.0 + PLACEMENT_GAP;
    assert_eq!(placed_at(&t.0, "b1.html"), (0.0, 0.0));
    assert_eq!(placed_at(&t.0, "b3.html"), (step, 0.0));
    assert_eq!(repacked.boards["b2.html"].group.as_deref(), Some("Screens"));

    // Placing the copy again (the Studio re-sending its placement) keeps it where it is.
    write_ui_checked(
        &t.0,
        "b2-copy",
        "<main>Copy</main>",
        None,
        None,
        Some(true),
        Some("b2.html"),
    )
    .unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(placed_at(&t.0, "b2-copy.html"), beside);
    assert!(!canvas.boards["b2-copy.html"].auto);
}

#[test]
fn repack_rejects_invalid_measurements_and_keeps_owners() {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name": "home", "html": "<main>Home</main>"}),
        Some("thread-a"),
    )
    .unwrap();
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    for bad in [f64::NAN, -1.0, f64::INFINITY] {
        let error = canvas_repack(&t.0, &measured(&[("home.html", bad)]), Some(revision));
        assert_eq!(error.unwrap_err(), "Invalid measured height.");
    }
    assert!(canvas_repack(&t.0, &measured(&[("../x.html", 10.0)]), Some(revision)).is_err());
    // An oversized measurement is clamped to 6000 px.
    agent_write(&t.0, "a", "<main>A</main>");
    for i in 0..3 {
        agent_write(&t.0, &format!("c{i}"), "<main>C</main>");
    }
    let revision = canvas_read(&t.0).unwrap().modified.unwrap();
    let heights = measured(&[("a.html", 1e9)]);
    canvas_repack(&t.0, &heights, Some(revision)).unwrap();
    let below = 6000.0 + BOARD_HEADER + PLACEMENT_GAP;
    let canvas = canvas_read(&t.0).unwrap();
    let lowest = canvas
        .boards
        .values()
        .map(|b| b.y)
        .reduce(f64::max)
        .unwrap();
    assert_eq!(lowest, below);
    assert_eq!(
        canvas.boards["home.html"].session_id.as_deref(),
        Some("thread-a")
    );
}

#[test]
fn measured_heights_deserialize_from_the_ipc_shape() {
    let heights: MeasuredHeights =
        serde_json::from_value(json!({"home.html": 1200, "about.html": 640.5})).unwrap();
    assert_eq!(heights.0["home.html"], 1200.0);
    assert_eq!(heights.0["about.html"], 640.5);
}

#[test]
fn read_only_workers_are_offered_no_design_changes() {
    let tools = read_only_catalog();
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    for mutating in MUTATING_TOOLS {
        assert!(!names.iter().any(|name| name == mutating), "{mutating}");
    }
    for read in READ_ONLY {
        assert!(names.iter().any(|name| name == read), "{read}");
    }
    let system = tools
        .iter()
        .find(|tool| tool["name"] == "pandacode_design_system")
        .unwrap();
    assert_eq!(
        system["inputSchema"]["properties"],
        json!({"action": {"type": "string", "enum": ["read"]}})
    );
    // Every tool a read-only worker sees runs without approval.
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        assert!(
            !requires_approval(name, &json!({"action": "read"})),
            "{name}"
        );
    }
}

#[test]
fn write_tool_and_studio_instructions_ask_for_a_declared_height() {
    let write = catalog()
        .into_iter()
        .find(|tool| tool["name"] == "pandacode_design_write")
        .unwrap();
    assert!(write["description"]
        .as_str()
        .unwrap()
        .contains("<meta name=\"artboard-height\">"));
    assert!(STUDIO_INSTRUCTIONS.contains("<meta name=\"artboard-height\" content=\"...\">"));
}

#[cfg(unix)]
mod locks {
    use super::*;
    use std::time::Duration;

    struct RecoveryDir(PathBuf);
    impl RecoveryDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "pandacode-design-locks-{}",
                uuid::Uuid::new_v4().simple()
            ));
            crate::design::transaction::TEST_RECOVERY_DIR
                .with_borrow_mut(|slot| *slot = Some(dir.clone()));
            Self(dir)
        }
        fn lock(&self, key: &str) -> PathBuf {
            self.0.join(format!("{key}.lock"))
        }
    }
    impl Drop for RecoveryDir {
        fn drop(&mut self) {
            crate::design::transaction::TEST_RECOVERY_DIR.with_borrow_mut(|slot| *slot = None);
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recovery_locks_of_vanished_checkouts_are_pruned_while_held() {
        let recovery = RecoveryDir::new();
        let t = checkout();
        write(&t.0, "home", "<main>Home</main>").unwrap();
        let key = checkout_lock_key(&t.0).unwrap();
        let live = recovery.lock(&key);
        // The lock records the checkout it guards.
        assert_eq!(fs::read(&live).unwrap(), t.0.as_os_str().as_encoded_bytes());
        // A live checkout's lock survives any sweep.
        assert_eq!(sweep_recovery_locks(Duration::ZERO).unwrap(), 0);
        assert!(live.exists());

        // A lock recording a vanished checkout, and one from before records existed.
        let gone = recovery.lock("unix-1-dead");
        fs::write(&gone, "/nonexistent/pandacode/checkout").unwrap();
        let legacy = recovery.lock("unix-1-beef");
        fs::write(&legacy, "").unwrap();
        // Too young for the age-bounded sweep.
        assert_eq!(sweep_recovery_locks(LOCK_SWEEP_AGE).unwrap(), 0);
        assert!(gone.exists() && legacy.exists());

        // A held lock and a lock with a waiting journal are kept.
        let held = fs::OpenOptions::new().write(true).open(&gone).unwrap();
        held.lock().unwrap();
        fs::write(recovery.0.join("unix-1-beef-0123.json"), "{}").unwrap();
        assert_eq!(sweep_recovery_locks(Duration::ZERO).unwrap(), 0);
        assert!(gone.exists() && legacy.exists());
        held.unlock().unwrap();
        fs::remove_file(recovery.0.join("unix-1-beef-0123.json")).unwrap();
        assert_eq!(sweep_recovery_locks(Duration::ZERO).unwrap(), 2);
        assert!(!gone.exists() && !legacy.exists());
        assert!(live.exists());

        // Removing the checkout (as worktree removal does) prunes its lock.
        let root = t.0.clone();
        drop(t);
        assert!(checkout_lock_key(&root).is_none());
        assert!(prune_removed_checkout_lock(&key).unwrap());
        assert!(!live.exists());
        assert!(!prune_removed_checkout_lock(&key).unwrap());
    }

    #[test]
    fn a_lock_pruned_while_waiting_is_reopened() {
        let recovery = RecoveryDir::new();
        fs::create_dir_all(&recovery.0).unwrap();
        let path = recovery.lock("unix-2-cafe");
        let first = crate::design::transaction::lock_recovery_state(&path, true, true)
            .unwrap()
            .unwrap();
        // Pruned behind the holder's back: the holder's file is no longer the lock.
        fs::remove_file(&path).unwrap();
        assert!(!crate::design::transaction::lock_still_linked(&path, &first).unwrap());
        first.unlock().unwrap();
        // A reader finds no lock; a writer creates a fresh, linked one.
        assert!(
            crate::design::transaction::lock_recovery_state(&path, false, false)
                .unwrap()
                .is_none()
        );
        let second = crate::design::transaction::lock_recovery_state(&path, true, true)
            .unwrap()
            .unwrap();
        assert!(crate::design::transaction::lock_still_linked(&path, &second).unwrap());
    }
}
