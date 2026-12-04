use super::*;

#[test]
fn an_unchanged_write_after_this_tasks_own_earlier_edit_stays_clean() {
    // The tracker already holds this path's baseline from an earlier tool call this turn,
    // and the second write leaves the bytes that tool left: a real no-op, not a lost race.
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/a.txt", "one\n");
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    tracker.observe_tool("first", &native("first", "running", &["src/a.txt"]));
    f.write("src/a.txt", "one\ntwo\n");
    tracker.observe_tool("first", &native("first", "completed", &["src/a.txt"]));
    tracker.observe_tool("same", &native("same", "running", &["src/a.txt"]));
    f.write("src/a.txt", "one\ntwo\n");
    tracker.observe_tool("same", &native("same", "completed", &["src/a.txt"]));
    let captured = tracker.finish().unwrap();
    assert_eq!(captured.summary.files.len(), 1);
    assert_eq!((captured.summary.additions, captured.summary.deletions), (1, 0));
    assert!(!captured.summary.truncated, "{:?}", captured.summary.error);
    // A write that beat its baseline after such an edit is still flagged.
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/a.txt", "one\n");
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    tracker.observe_tool("first", &native("first", "running", &["src/a.txt"]));
    f.write("src/a.txt", "one\ntwo\n");
    tracker.observe_tool("first", &native("first", "completed", &["src/a.txt"]));
    f.write("src/a.txt", "one\ntwo\nthree\n");
    tracker.observe_tool("late", &native("late", "running", &["src/a.txt"]));
    tracker.observe_tool("late", &native("late", "completed", &["src/a.txt"]));
    assert!(tracker.finish().unwrap().summary.truncated, "a lost race is never silently clean");
}

/// Sets `path`'s modification time to `age` before now.
fn modified_ago(f: &crate::turn_changes::tests::Fixture, path: &str, age: std::time::Duration) {
    let file = std::fs::File::options().write(true).open(f.root.join(path)).unwrap();
    file.set_modified(std::time::SystemTime::now() - age).unwrap();
}

#[test]
fn a_native_write_to_a_file_modified_just_before_the_turn_is_flagged_partial() {
    // File systems keep coarse modification times (1–2 s on some), so a write landing in
    // this turn can read as just before it: when in doubt the turn is marked partial.
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/a.txt", "one\n");
    modified_ago(&f, "src/a.txt", std::time::Duration::from_millis(500));
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    tracker.observe_tool("noop", &native("noop", "running", &["src/a.txt"]));
    tracker.observe_tool("noop", &native("noop", "completed", &["src/a.txt"]));
    let captured = tracker.finish().unwrap();
    assert!(captured.summary.files.is_empty());
    assert!(captured.summary.truncated, "a modification time within the resolution slack is never trusted");
}

#[test]
fn a_native_write_to_a_file_untouched_this_turn_stays_clean() {
    // The file's bytes predate the turn, and the tool left them alone: truly no change.
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/a.txt", "one\n");
    modified_ago(&f, "src/a.txt", std::time::Duration::from_secs(3600));
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    tracker.observe_tool("noop", &native("noop", "running", &["src/a.txt"]));
    tracker.observe_tool("noop", &native("noop", "completed", &["src/a.txt"]));
    let captured = tracker.finish().unwrap();
    assert!(captured.summary.files.is_empty());
    assert!(!captured.summary.truncated, "{:?}", captured.summary.error);
}

#[test]
fn native_edit_tools_are_captured_without_a_handshake() {
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/a.txt", "one\n");
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    // The baseline is taken when the running event arrives, before the tool writes.
    tracker.observe_tool("edit", &native("edit", "running", &["src/a.txt"]));
    f.write("src/a.txt", "one\ntwo\n");
    tracker.observe_tool("edit", &native("edit", "completed", &["src/a.txt"]));
    let captured = tracker.finish().unwrap();
    assert_eq!(captured.summary.files.len(), 1);
    assert_eq!((captured.summary.additions, captured.summary.deletions), (1, 0));
    assert!(!captured.summary.truncated);
}

#[test]
fn a_native_baseline_that_lost_the_race_is_flagged_never_silently_clean() {
    // A harness running without approvals may apply the edit before its event reaches
    // PandaCode; the baseline then already holds the new bytes. That must never read as
    // "no changes": the turn is marked partial so the user knows edits were omitted.
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/a.txt", "one\n");
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    f.write("src/a.txt", "one\ntwo\n");
    tracker.observe_tool("late", &native("late", "running", &["src/a.txt"]));
    tracker.observe_tool("late", &native("late", "completed", &["src/a.txt"]));
    let captured = tracker.finish().unwrap();
    assert!(captured.summary.files.is_empty());
    assert!(captured.summary.truncated);
    assert!(captured.summary.error.is_some());
}

#[test]
fn an_explicit_capture_completed_without_changes_stays_clean() {
    // A shell batch that turned out to change nothing is not a lost race.
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("a.txt", "one\n");
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    let begun = tracker.report(json!({"action":"begin","paths":["a.txt"]})).unwrap();
    tracker.report(json!({"action":"complete","captureId":begun["captureId"],"paths":["a.txt"]})).unwrap();
    let captured = tracker.finish().unwrap();
    assert!(captured.summary.files.is_empty() && !captured.summary.truncated);
}
