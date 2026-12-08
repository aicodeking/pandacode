//! `pandacode_design_list` shares the checkout lock with other reads, and never settles a
//! pending transaction under that shared hold.
use super::*;
use std::sync::mpsc;
use std::time::Duration;

/// Long enough for a list that should run at once; a list that waits for the held lock
/// would block for the whole of it.
const RUNS_BESIDE: Duration = Duration::from_secs(20);

#[test]
fn list_runs_while_another_reader_holds_the_checkout() {
    let t = checkout();
    write(&t.0, "home", "<p/>").unwrap();
    let root = t.0.as_path();
    let (listed_tx, listed_rx) = mpsc::channel();
    let (inside_tx, inside_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        // The reader keeps its shared hold until the list has answered (or times out): an
        // exclusive list would wait for it, and the reader would see no answer.
        let reader = scope.spawn(move || {
            with_checkout_read_lock(root, || {
                inside_tx.send(()).unwrap();
                Ok(listed_rx.recv_timeout(RUNS_BESIDE))
            })
            .unwrap()
        });
        inside_rx.recv().unwrap();
        let lister = scope.spawn(move || {
            let listed = tool(root, "pandacode_design_list", &json!({}));
            let _ = listed_tx.send(listed.is_ok());
            listed
        });
        assert_eq!(
            reader.join().unwrap(),
            Ok(true),
            "the list did not run beside another reader"
        );
        let listed = lister.join().unwrap().unwrap();
        assert_eq!(listed["artboards"][0]["name"], "home.html");
    });
}

#[test]
fn list_settles_a_pending_journal_only_under_the_exclusive_lock() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    pending_delete(&dir, &[]).unwrap();
    let journal = dir.recovery_path().unwrap();
    let pending: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let quarantine = pending["delete"]["quarantine"].as_str().unwrap();
    dir.rename_file("hero.html", quarantine).unwrap();
    drop(dir);
    let root = t.0.as_path();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (inside_tx, inside_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            with_checkout_read_lock(root, || {
                inside_tx.send(()).unwrap();
                let _ = release_rx.recv();
                Ok(())
            })
        });
        inside_rx.recv().unwrap();
        let lister = scope.spawn(move || tool(root, "pandacode_design_list", &json!({})));
        // With a journal pending, the list waits for the exclusive lock rather than
        // replaying the transaction beside the reader.
        std::thread::sleep(Duration::from_millis(200));
        assert!(!lister.is_finished(), "the list settled under a shared hold");
        assert!(journal.exists());
        release_tx.send(()).unwrap();
        reader.join().unwrap().unwrap();
        let listed = lister.join().unwrap().unwrap();
        let names: Vec<_> = listed["artboards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|board| board["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["home.html"]);
    });
    assert!(!journal.exists());
    assert!(!folder.join("hero.html").exists());
}

/// Git and worktree operations take the exclusive checkout lock, which reaches Design's
/// recovery lock only through the hook registered at startup: with it registered, a
/// pending design journal still settles before the Git action runs.
#[test]
fn git_exclusive_checkout_lock_settles_a_pending_journal_through_the_hook() {
    let t = round9_delete_fixture();
    let folder = t.0.join(DIR);
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    pending_delete(&dir, &[]).unwrap();
    let journal = dir.recovery_path().unwrap();
    let pending: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let quarantine = pending["delete"]["quarantine"].as_str().unwrap().to_owned();
    dir.rename_file("hero.html", &quarantine).unwrap();
    drop(dir);
    let root = t.0.as_path();
    with_checkout_write_lock(root, || {
        let lock = pinned_recovery_lock(root).expect("the hook pins Design's recovery lock");
        assert!(lock.is_exclusive(), "Git holds the recovery lock exclusively");
        with_recovered_design(root, || {
            assert!(!journal.exists(), "the journal settled before the Git action");
            Ok(())
        })
    })
    .unwrap();
    assert!(!folder.join("hero.html").exists());
    assert!(!folder.join(&quarantine).exists());
}
