//! Checkout locking: checked deletes, recovery folders, worktree locks and branch switches.
use super::*;

#[test]
fn checked_delete_requires_a_fresh_unreadable_board_revision() {
    let t = checkout();
    let file = t.0.join(DIR).join("home.html");
    let remove =
        |modified| with_checkout_lock(&t.0, || delete_unlocked(&t.0, "home.html", Some(modified)));

    for damaged in [vec![0xff; 3], vec![b'x'; MAX_ARTBOARD as usize + 1]] {
        write(&t.0, "home.html", "<p>Readable</p>").unwrap();
        fs::write(&file, &damaged).unwrap();
        let unreadable = list(&t.0).unwrap().pop().unwrap();
        assert!(unreadable.error.is_some());
        assert_ne!(unreadable.modified, 0);
        assert_eq!(list(&t.0).unwrap()[0].modified, unreadable.modified);

        let repaired = file.with_extension("tmp");
        fs::write(&repaired, "<p>Repaired</p>").unwrap();
        fs::remove_file(&file).unwrap();
        fs::rename(repaired, &file).unwrap();
        assert!(remove(unreadable.modified).unwrap_err().contains("changed"));
        assert_eq!(read(&t.0, "home.html").unwrap(), "<p>Repaired</p>");

        fs::write(&file, damaged).unwrap();
        let current = list(&t.0).unwrap().pop().unwrap();
        assert_eq!(remove(current.modified).unwrap(), "home.html");
    }
}


#[cfg(unix)]
#[test]
fn checkout_branch_switch_uses_private_coordination_outside_an_ancestor() {
    use super::super::transaction::{TEST_RECOVERY_DIR, TEST_RECOVERY_TEMP_BASE};
    use std::os::unix::fs::MetadataExt;

    let fixture = checkout();
    let root = fixture.0.join("home-project");
    let temp = fixture.0.join("temp");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&temp).unwrap();
    let inside = root.join(".pandacode-design-txns");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "first"]);
    TEST_RECOVERY_DIR.with_borrow_mut(|dir| *dir = Some(inside.clone()));
    TEST_RECOVERY_TEMP_BASE.with_borrow_mut(|dir| *dir = Some(temp.clone()));
    let before = checkout_token(&root).unwrap();
    let switched = with_expected_checkout_lock(&root, Some(&before), || {
        with_recovered_design(&root, || {
            git(&["symbolic-ref", "HEAD", "refs/heads/second"]);
            Ok(())
        })
    });
    let after = checkout_token(&root).unwrap();
    TEST_RECOVERY_DIR.with_borrow_mut(|dir| *dir = None);
    TEST_RECOVERY_TEMP_BASE.with_borrow_mut(|dir| *dir = None);
    switched.unwrap();

    assert_ne!(before, after);
    assert!(!inside.exists());
    assert!(!root.join(DIR).exists());
    let fallback = temp.join(format!("pandacode-design-{}", unsafe { libc::geteuid() }));
    let metadata = fs::symlink_metadata(&fallback).unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o700);
    assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
    assert_eq!(fs::read_dir(fallback).unwrap().count(), 1);
}

#[test]
fn git_admission_reserves_the_checkout_before_the_first_design_write() {
    use super::super::transaction::{
        lock_recovery_state, recovery_lock_path, short_recovery_lock_wait, RECOVERY_BUSY_ERROR,
    };

    let t = checkout();
    #[cfg(unix)]
    let coordination = checkout();
    #[cfg(unix)]
    let _recovery = RecoveryOverride::new(&coordination.0.join("txns"), None);
    let checkout = open_checkout_dir(&t.0).unwrap();
    let path = recovery_lock_path(&checkout.canonical, &checkout.physical_key(), false).unwrap();
    drop(checkout);
    assert!(!path.exists());
    with_expected_checkout_lock(&t.0, None, || {
        assert!(path.exists());
        with_recovered_design(&t.0, || {
            // Open an independent file descriptor, bypassing the in-process checkout
            // lock just as the first Design writer in a second process would.
            let _wait = short_recovery_lock_wait();
            assert_eq!(
                lock_recovery_state(&path, true, true).unwrap_err(),
                RECOVERY_BUSY_ERROR
            );
            assert!(!t.0.join(DIR).exists());
            Ok(())
        })
    }).unwrap();
    assert!(lock_recovery_state(&path, false, true).unwrap().is_some());
    write(&t.0, "home", "<p>First design</p>").unwrap();
}


#[cfg(unix)]
#[test]
fn exclusive_checkout_locks_do_not_need_design_recovery_state_without_designs() {
    let t = checkout();
    let outside = checkout();
    // An unusable recovery folder: a file where the folder should be.
    let blocked = outside.0.join("txns");
    fs::write(&blocked, "not a folder").unwrap();
    let _recovery = RecoveryOverride::new(&blocked, None);
    // Branch switches, worktree changes and Connect discards all take this lock.
    let token = checkout_token(&t.0).unwrap();
    with_expected_checkout_lock(&t.0, Some(&token), || {
        with_recovered_design(&t.0, || Ok(()))
    })
    .unwrap();
    with_checkout_write_lock(&t.0, || Ok(())).unwrap();
    assert!(blocked.is_file());
    // A design write still fails, clearly and without a path.
    let error = write(&t.0, "home", "<p>Home</p>").unwrap_err();
    assert_eq!(error, super::super::transaction::RECOVERY_UNAVAILABLE);
    // With designs but nowhere to keep recovery state, no design write can be in flight
    // and no journal can be pending, so Git still goes ahead.
    fs::create_dir_all(t.0.join(DIR)).unwrap();
    with_expected_checkout_lock(&t.0, None, || Ok(())).unwrap();
}


#[cfg(unix)]
#[test]
fn unusable_recovery_folder_falls_back_to_a_private_local_folder() {
    use std::os::unix::fs::MetadataExt;
    let t = checkout();
    let outside = checkout();
    let temp = outside.0.join("temp");
    fs::create_dir(&temp).unwrap();
    let blocked = outside.0.join("txns");
    fs::write(&blocked, "not a folder").unwrap();
    let _recovery = RecoveryOverride::new(&blocked, Some(&temp));
    write(&t.0, "home", "<p>Home</p>").unwrap();
    with_expected_checkout_lock(&t.0, None, || Ok(())).unwrap();
    let fallback = temp.join(format!("pandacode-design-{}", unsafe { libc::geteuid() }));
    let metadata = fs::symlink_metadata(&fallback).unwrap();
    assert!(metadata.is_dir());
    assert_eq!(metadata.mode() & 0o7777, 0o700);
    assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
}


#[cfg(unix)]
#[test]
fn recovery_folder_with_a_drifted_mode_is_repaired() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let t = checkout();
    let outside = checkout();
    let private = outside.0.join("txns");
    fs::create_dir(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755)).unwrap();
    let _recovery = RecoveryOverride::new(&private, None);
    fs::create_dir_all(t.0.join(DIR)).unwrap();
    with_expected_checkout_lock(&t.0, None, || Ok(())).unwrap();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    assert_eq!(
        fs::symlink_metadata(&private).unwrap().mode() & 0o7777,
        0o700
    );
    // A symlink in its place is never followed or repaired.
    let target = outside.0.join("elsewhere");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    let link = outside.0.join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(super::super::transaction::repair_private_dir(&link).is_err());
    assert_eq!(
        fs::metadata(&target).unwrap().mode() & 0o7777,
        0o755
    );
}


#[test]
fn a_busy_recovery_lock_is_worded_for_checkout_operations() {
    let t = checkout();
    let dir = design_dir(&t.0, true).unwrap().unwrap();
    let held = dir.lock_recovery_state().unwrap();
    let wait = super::super::transaction::short_recovery_lock_wait();
    let error = with_expected_checkout_lock(&t.0, None, || Ok(())).unwrap_err();
    drop(wait);
    assert_eq!(error, super::super::checkout_recovery::CHECKOUT_BUSY);
    assert!(!error.contains("Design"), "{error}");
    drop(held);
    with_expected_checkout_lock(&t.0, None, || Ok(())).unwrap();
}


#[test]
fn worktree_dual_locks_sort_physical_keys_and_deduplicate_aliases() {
    let a = checkout();
    let b = checkout();
    let key = |path| checkout_key(&open_checkout_dir(path).unwrap());
    let (low, high) = if key(&a.0) < key(&b.0) {
        (&a.0, &b.0)
    } else {
        (&b.0, &a.0)
    };
    let high_key = key(high);
    std::thread::scope(|scope| {
        let (entered, observed) = std::sync::mpsc::channel();
        let worker = with_checkout_lock(high, || {
            let worker = scope.spawn(move || {
                with_two_checkout_locks(high, low, || {
                    entered.send(()).unwrap();
                    Ok(())
                })
            });
            wait_for_checkout_waiter(&high_key);
            let low_lock = CHECKOUT_LOCKS
                .lock()
                .unwrap()
                .get(&key(low))
                .and_then(std::sync::Weak::upgrade)
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while low_lock.try_write().is_ok() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "lower key was not locked first"
                );
                std::thread::yield_now();
            }
            assert!(observed.try_recv().is_err());
            Ok(worker)
        })
        .unwrap();
        worker.join().unwrap().unwrap();
        observed.try_recv().unwrap();
    });

    with_two_checkout_locks(low, &low.join("."), || {
        let (one, _) = checkout_identity_and_token(low)?;
        let (other, _) = checkout_identity_and_token(&low.join("."))?;
        assert!(one.same_directory(&other));
        Ok(())
    })
    .unwrap();
}


#[test]
fn worktree_merge_and_remove_wait_for_design_and_recover_before_git() {
    use crate::workspace::{create_worktree, merge_worktree, remove_worktree, Trust};
    let t = checkout();
    let main = t.0.join("project");
    fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&main)
            .args([
                "-c",
                "user.name=PandaCode",
                "-c",
                "user.email=design@example.test",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    write(&main, "home", "<p>Original</p>").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "Design"]);
    let source = create_worktree(&main, "design-lock".into()).unwrap();
    let key = checkout_key(&open_checkout_dir(&source).unwrap());
    let stage_incomplete = |path| {
        let dir = design_dir(path, false)?.unwrap();
        let bytes = b"<p>Incomplete</p>";
        dir.begin_targets_transaction(&[TransactionTarget::replace("home.html", bytes)])?;
        dir.write_atomic("home.html", bytes)?;
        dir.recovery_path()
    };

    let main_journal = with_checkout_lock(&main, || stage_incomplete(&main)).unwrap();
    std::thread::scope(|scope| {
        let (merge, source_journal) = with_checkout_lock(&source, || {
            let source_journal = stage_incomplete(&source)?;
            let merge = scope.spawn(|| merge_worktree(&main, &source, Trust::Desktop));
            wait_for_checkout_waiter(&key);
            assert!(source_journal.exists());
            assert!(!merge.is_finished());
            Ok((merge, source_journal))
        })
        .unwrap();
        assert_eq!(merge.join().unwrap().unwrap().commits, 0);
        assert!(!source_journal.exists());
    });
    assert!(!main_journal.exists());
    assert_eq!(read(&main, "home").unwrap(), "<p>Original</p>");
    assert_eq!(read(&source, "home").unwrap(), "<p>Original</p>");

    std::thread::scope(|scope| {
        let (remove, journal) = with_checkout_lock(&source, || {
            let journal = stage_incomplete(&source)?;
            let remove = scope.spawn(|| remove_worktree(&main, &source, None, false));
            wait_for_checkout_waiter(&key);
            assert!(journal.exists());
            assert!(!remove.is_finished());
            Ok((remove, journal))
        })
        .unwrap();
        assert!(remove.join().unwrap().unwrap().removed);
        assert!(!journal.exists());
    });
    assert!(!source.exists());
}


#[cfg(unix)]
#[test]
fn round22_mcp_keeps_raw_checkout_and_requires_worktree_git_metadata() {
    let base = checkout();
    let project_path = base.0.join("project");
    let parent = base.0.join("parent");
    let root = parent.join("worktree");
    fs::create_dir(&project_path).unwrap();
    fs::create_dir_all(&root).unwrap();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&project_path).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let worktree = store
        .create_worktree_session_on(&task, &root, None)
        .unwrap();
    let run = || {
        let (_, root) = task_root_from(&store, &worktree.id, false)?;
        tool(&root, "pandacode_design_list", &json!({}))
    };
    assert_eq!(
        run().unwrap_err(),
        "Worktree checkout is unavailable. Its Git metadata is missing or invalid."
    );
    fs::write(root.join(".git"), "gitdir: fixture").unwrap();
    assert!(run().is_err());
    register_test_worktree(&project_path, &root);
    assert!(run().is_ok());
    let pointer = parent.join("git-pointer");
    fs::rename(root.join(".git"), &pointer).unwrap();
    std::os::unix::fs::symlink(&pointer, root.join(".git")).unwrap();
    assert!(run().is_err());
    fs::remove_file(root.join(".git")).unwrap();
    fs::rename(&pointer, root.join(".git")).unwrap();
    assert!(run().is_ok());

    let moved_leaf = parent.join("moved");
    fs::rename(&root, &moved_leaf).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(run().is_err());
    fs::remove_dir(&root).unwrap();
    std::os::unix::fs::symlink(&moved_leaf, &root).unwrap();
    assert!(run().is_err());
    fs::remove_file(&root).unwrap();
    fs::rename(&moved_leaf, &root).unwrap();

    let moved_parent = base.0.join("moved");
    fs::rename(&parent, &moved_parent).unwrap();
    std::os::unix::fs::symlink(&moved_parent, &parent).unwrap();
    assert!(run().is_err());
}


#[test]
fn expected_checkout_rejects_a_stale_worktree() {
    let root = checkout();
    let other = checkout();
    assert!(verify_expected_checkout(&root.0, None).is_ok());
    assert!(verify_expected_checkout(&root.0, Some("")).is_err());
    assert!(verify_expected_checkout(&root.0, root.0.to_str()).is_ok());
    assert_eq!(
        verify_expected_checkout(&root.0, other.0.to_str()).unwrap_err(),
        "Checkout changed since this view loaded. Refresh before editing."
    );
}


#[test]
fn archived_desktop_thread_cannot_mutate_design() {
    let t = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&t.0).unwrap();
    let task = store
        .create_session(&project.id, "codex", "default", "ask")
        .unwrap();
    store
        .db
        .execute("UPDATE sessions SET archived=1 WHERE id=?1", [&task.id])
        .unwrap();
    let store = Mutex::new(store);
    let error = with_desktop_mutation_checkout(
        &store,
        &project.id,
        Some(&task.id),
        &t.0,
        Some(&checkout_token(&t.0).unwrap()),
        |_| -> Result<()> { panic!("archived mutation ran") },
    )
    .unwrap_err();
    assert_eq!(
        error,
        "This thread is archived. Restore it to edit designs."
    );
}


#[test]
fn pending_desktop_save_revalidates_after_the_checkout_lock() {
    let root = checkout();
    let worktree = checkout();
    fs::write(worktree.0.join(".git"), "gitdir: elsewhere").unwrap();
    let store = Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap());
    let (project, task) = {
        let store = store.lock().unwrap();
        let project = store.add_project(&root.0).unwrap();
        let task = store
            .create_session(&project.id, "codex", "default", "ask")
            .unwrap();
        (project, task)
    };
    let token = checkout_token(&root.0).unwrap();
    std::thread::scope(|scope| {
        let save = with_checkout_lock(&root.0, || {
            let save = scope.spawn(|| {
                with_desktop_mutation_checkout(
                    &store,
                    &project.id,
                    Some(&task.id),
                    &root.0,
                    Some(&token),
                    |path| canvas_save_checked(path, &CanvasState::default(), None),
                )
            });
            let pinned = in_checkout(&root.0, |checkout| {
                #[cfg(unix)]
                let key = checkout.identity;
                #[cfg(not(unix))]
                let key = checkout.canonical.clone();
                Ok(CHECKOUT_LOCKS.lock().unwrap()[&key].clone())
            })?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while pinned.strong_count() < 2 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "save did not reach the checkout lock"
                );
                std::thread::yield_now();
            }
            let _gate = crate::task_mode_gate::write();
            store
                .lock()
                .unwrap()
                .attach_worktree(&task.id, &worktree.0, "draft")?;
            Ok(save)
        })
        .unwrap();
        assert_eq!(
            save.join().unwrap().unwrap_err(),
            "Design checkout changed. Reload before editing."
        );
    });
    assert!(!root.0.join(DIR).join("canvas.json").exists());
    assert!(!worktree.0.join(DIR).join("canvas.json").exists());
}


#[cfg(unix)]
#[test]
fn checkout_snapshot_id_rejects_a_new_directory_at_the_same_path() {
    let base = checkout();
    let root = base.0.join("checkout");
    fs::create_dir(&root).unwrap();
    write(&root, "home", "original").unwrap();
    let snapshot = read_snapshot(&root, "home").unwrap();
    let id = snapshot.checkout_id.as_deref().unwrap();
    for snapshot in [
        serde_json::to_value(&snapshot).unwrap(),
        serde_json::to_value(comments_snapshot(&root).unwrap()).unwrap(),
        serde_json::to_value(system_read(&root).unwrap()).unwrap(),
        serde_json::to_value(canvas_read(&root).unwrap()).unwrap(),
    ] {
        assert_eq!(snapshot["checkoutId"], id);
    }
    assert!(verify_expected_checkout(&root, Some(id)).is_ok());

    fs::rename(&root, base.0.join("original")).unwrap();
    fs::create_dir(&root).unwrap();
    assert_eq!(
        verify_expected_checkout(&root, Some(id)).unwrap_err(),
        "Checkout changed since this view loaded. Refresh before editing."
    );
}


#[test]
fn design_plan_mode_allows_reads_and_refuses_changes() {
    let root = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root.0).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "plan")
        .unwrap();
    for (name, args, protected) in [
        ("pandacode_design_list", json!({}), false),
        ("pandacode_design_comments", json!({}), false),
        ("pandacode_design_inspect", json!({"name":"home"}), false),
        ("pandacode_design_screenshot", json!({"name":"home"}), false),
        ("pandacode_design_system", json!({"action":"read"}), false),
        (
            "pandacode_design_write",
            json!({"name":"home","html":""}),
            true,
        ),
        ("pandacode_design_patch", json!({"name":"home"}), true),
        ("pandacode_design_resolve", json!({"id":"comment"}), true),
        ("pandacode_design_system", json!({"action":"write"}), true),
        ("pandacode_design_system", json!({"action":"extract"}), true),
    ] {
        let changes = requires_approval(name, &args);
        assert_eq!(changes, protected, "{name} {args}");
        let result = task_root_from(&store, &task.id, changes);
        if protected {
            assert_eq!(
                result.unwrap_err(),
                "This host action is unavailable in Plan mode"
            );
        } else {
            assert_eq!(result.unwrap(), (project.id.clone(), root.0.clone()));
        }
    }
    for args in [json!({}), json!({"action": 1}), json!({"action":"invalid"})] {
        assert!(requires_approval("pandacode_design_system", &args));
    }
    assert!(requires_approval("pandacode_design_future", &json!({})));
    assert!(!requires_approval("pandacode_open_browser", &json!({})));
}


#[cfg(unix)]
#[test]
fn design_directory_refuses_a_symlink_at_the_checkout_root() {
    let root = checkout();
    let outside = checkout();
    let linked = root.0.join("linked");
    std::os::unix::fs::symlink(&outside.0, &linked).unwrap();
    assert!(design_dir(&linked, true).is_err());
    assert!(!outside.0.join(".pandacode").exists());
}
