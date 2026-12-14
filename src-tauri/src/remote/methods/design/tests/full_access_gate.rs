//! The Full-access gate of phone comment writes: Full-mode tasks, team leads, live
//! harnesses and replaced checkouts, and the mode gate released before disk I/O.
use super::*;

fn assert_full_admission_skips_comment_write<T: Send>(
    setup: impl FnOnce(&Store, &str) -> T,
    admit: impl FnOnce(&crate::AppState, &str, T) -> Result<()> + Send,
) {
    use std::{
        sync::{mpsc, Arc},
        time::Duration,
    };

    let root = std::env::temp_dir().join(format!(
        "pandacode-comment-admission-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let db = Store::open(Path::new(":memory:")).unwrap();
    let project = db.add_project(&root).unwrap().id;
    let admission_input = setup(&db, &project);
    let state = crate::AppState {
        store: Arc::new(Mutex::new(db)),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let target = Target::Project(project.clone());
    std::thread::scope(|scope| {
        let (started, starting) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let state = &state;
        with_comment_checkout(&state.store, &target, false, true, None, |_| {
            let writer = scope.spawn(move || {
                started.send(()).unwrap();
                done.send(admit(state, &project, admission_input)).unwrap();
            });
            starting.recv().unwrap();
            // The gate covers only authorization: admission never waits on the write.
            finished
                .recv_timeout(Duration::from_secs(10))
                .expect("admission waited on the comment write")
                .unwrap();
            writer.join().unwrap();
            drop(
                state
                    .store
                    .try_lock()
                    .expect("comment write held the Store"),
            );
            Ok(())
        })
        .unwrap();
        let denied = with_comment_checkout(&state.store, &target, false, true, None, |_| {
            panic!("Full checkout accepted")
        });
        assert_eq!(denied, Err::<(), _>(full_access_off()));
    });
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn control_comment_releases_gate_for_desktop_task_creation() {
    assert_full_admission_skips_comment_write(
        |_, _| (),
        |state, project, ()| {
            crate::create_desktop_task(
                &state.store,
                project,
                "codex",
                "default",
                Some("full".into()),
                false,
                true,
                None,
            )
            .map(drop)
        },
    );
}

#[test]
fn control_comment_releases_gate_for_connect_task_and_team_creation() {
    for team in [false, true] {
        assert_full_admission_skips_comment_write(
            |_, _| (),
            move |state, project, ()| {
                let mut start = crate::remote::start::parse(&json!({
                    "projectId": project, "provider": "codex", "model": "default", "prompt": "Hello"
                }))?;
                start.full_access = Some(true);
                start.team = team;
                crate::remote::start::create_host_task(&state.store, project, &start).map(drop)
            },
        );
    }
}

#[test]
fn control_comment_releases_gate_for_fork_creation() {
    assert_full_admission_skips_comment_write(
        |store, project| {
            let task = store
                .create_session(project, "codex", "default", "full")
                .unwrap();
            let message = store
                .insert_message(&task.id, "user", "Source prompt")
                .unwrap();
            // Keep the full source out of the published checkout set during the comment.
            store
                .db
                .execute("UPDATE sessions SET draft=1 WHERE id=?1", [&task.id])
                .unwrap();
            (task.id, message)
        },
        |state, _, (task, message)| {
            crate::task_controls::fork_saved_task(&state.store, &task, message, false).map(drop)
        },
    );
}

fn admit_comment_test_turn(
    state: &crate::AppState,
    task: String,
    team: Option<crate::architect::Admission>,
) -> Result<()> {
    let (tx, _rx) = crate::unbounded_channel();
    crate::prepare_task_run_in_project(
        state,
        task,
        Some("First prompt".into()),
        Vec::new(),
        tx,
        Default::default(),
        crate::RunAdmission {
            team,
            ..Default::default()
        },
    )
    .map(drop)
}

#[test]
fn control_comment_refuses_a_checkout_whose_team_can_promote_workers() {
    // Workers share their lead's checkout, so a team lead there refuses a Control pin
    // before any worker is promoted to full access; the promotion never meets a write.
    let root = std::env::temp_dir().join(format!(
        "pandacode-comment-promotion-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let db = Store::open(Path::new(":memory:")).unwrap();
    let project = db.add_project(&root).unwrap().id;
    let (task, team) = crate::architect::comment_gate_worker_fixture(&db, &project);
    let state = crate::AppState {
        store: std::sync::Arc::new(Mutex::new(db)),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let target = Target::Project(project);
    let comment = |full| {
        with_comment_checkout(&state.store, &target, full, true, None, |_| {
            assert!(full, "Control comment committed beside a team");
            Ok(())
        })
    };
    assert_eq!(comment(false), Err(full_access_off()));
    admit_comment_test_turn(&state, task, Some(team)).unwrap();
    assert_eq!(comment(false), Err(full_access_off()));
    assert!(comment(true).is_ok());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn control_comment_releases_gate_for_draft_publication() {
    assert_full_admission_skips_comment_write(
        |store, project| {
            let task = store
                .create_session(project, "codex", "default", "full")
                .unwrap();
            assert!(store.mark_draft(&task.id).unwrap().draft);
            task.id
        },
        |state, _, task| admit_comment_test_turn(state, task, None),
    );
}

#[cfg(unix)]
#[test]
fn control_comments_reject_a_full_checkout_replaced_by_a_symlink() {
    use std::{fs, os::unix::fs::symlink};

    let store = Store::open(Path::new(":memory:")).unwrap();
    let base = std::env::temp_dir().join(format!(
        "pandacode-design-full-checkout-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let root = base.join("project");
    let other = base.join("worktree");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(root.join(".git"), "gitdir: fixture").unwrap();
    fs::write(other.join(".git"), "gitdir: fixture").unwrap();
    let project = store.add_project(&root).unwrap();
    let full = store
        .create_session(&project.id, "codex", "m", "full")
        .unwrap();
    store
        .db
        .execute(
            "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
            rusqlite::params![other.to_str().unwrap(), full.id],
        )
        .unwrap();

    let allow = || {
        let roots = full_access_roots(&store).unwrap();
        let target = canvas::checkout_identity(&root).unwrap();
        allow_comment(&target, &root, &roots, canvas::checkout_identity_if_present)
    };
    assert!(allow().is_ok());
    fs::remove_dir_all(&other).unwrap();
    assert!(allow().is_ok());
    fs::write(&other, "regular file").unwrap();
    assert_eq!(allow(), Err(full_access_off()));
    fs::remove_file(&other).unwrap();
    symlink(&root, &other).unwrap();
    assert_eq!(allow(), Err(full_access_off()));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comments_compare_directory_identity_not_path_spelling() {
    let base = std::env::temp_dir().join(format!(
        "pandacode-design-respelled-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&base).unwrap();
    let root = base.canonicalize().unwrap();
    let target = canvas::checkout_identity(&root).unwrap();
    // A Full-access session stored under another spelling of the same directory
    // (`/Users/me/App` and `/users/me/app` on a case-insensitive volume).
    let respelled = root.with_file_name(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_uppercase(),
    );
    let same = target.respelled(respelled.clone());
    assert!(same.same_directory(&target));
    assert_eq!(
        allow_comment(&target, &root, std::slice::from_ref(&respelled), |_| Ok(
            Some(target.respelled(respelled.clone()))
        )),
        Err(full_access_off())
    );
    // A different directory under any spelling does not block the comment.
    let other = base.join("other");
    std::fs::create_dir(&other).unwrap();
    let other_identity = canvas::checkout_identity(&other).unwrap();
    assert!(!other_identity.same_directory(&target));
    assert!(
        allow_comment(&target, &root, std::slice::from_ref(&other), |_| Ok(Some(
            canvas::checkout_identity(&other).unwrap()
        )))
        .is_ok()
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comments_probe_checkouts_after_releasing_the_store_lock() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let base =
        std::env::temp_dir().join(format!("pandacode-design-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let root = base.join("project");
    let other = base.join("worktree");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join(".git"), "gitdir: fixture").unwrap();
    let project = store.add_project(&root).unwrap();
    for _ in 0..2 {
        let full = store
            .create_session(&project.id, "codex", "m", "full")
            .unwrap();
        store
            .db
            .execute(
                "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                rusqlite::params![other.to_str().unwrap(), full.id],
            )
            .unwrap();
    }
    let target = Target::Project(project.id.clone());
    let store = Mutex::new(store);
    let probed = std::cell::Cell::new(0);
    let probe = |path: &Path| {
        assert!(
            store.try_lock().is_ok(),
            "Store held while opening {}",
            path.display()
        );
        if path == other {
            probed.set(probed.get() + 1);
        }
        canvas::checkout_identity_if_present(path)
    };
    let (authorized, checkout) = authorize_comment(&store, &target, false, probe).unwrap();
    assert_eq!(
        probed.get(),
        2,
        "each stored Full-access checkout is opened"
    );
    assert_eq!(authorized, root);
    assert_eq!(checkout, canvas::checkout_token(&root).unwrap());
    // A match found outside the lock still refuses the comment.
    let shared = |path: &Path| {
        assert!(store.try_lock().is_ok());
        canvas::checkout_identity_if_present(if path == other { root.as_path() } else { path })
    };
    assert_eq!(
        authorize_comment(&store, &target, false, shared).unwrap_err(),
        full_access_off()
    );
    // Full access skips probing entirely.
    let never = |_: &Path| -> Result<Option<canvas::CheckoutIdentity>> {
        panic!("Full access probes no checkout")
    };
    assert!(authorize_comment(&store, &target, true, never).is_ok());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comments_refuse_team_leading_tasks_without_full_access() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let base =
        std::env::temp_dir().join(format!("pandacode-design-team-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let project = store.add_project(&base).unwrap();
    let lead = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let other = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let store = Mutex::new(store);
    let lead_target = Target::Task(lead.id.clone());
    let other_target = Target::Task(other.id.clone());
    let project_target = Target::Project(project.id.clone());
    let probe = canvas::checkout_identity_if_present;
    let comment = |target: &Target, full| authorize_comment(&store, target, full, probe);
    for target in [&lead_target, &other_target, &project_target] {
        assert!(comment(target, false).is_ok());
    }

    // Saving a team (configured, not yet running) makes its lead a Full-access root.
    store
        .lock()
        .unwrap()
        .db
        .execute(
            "INSERT INTO architect_teams(session_id,content) VALUES(?1,'{}')",
            [&lead.id],
        )
        .unwrap();
    assert_eq!(
        comment(&lead_target, false).unwrap_err(),
        crate::remote::host::TEAM_NEEDS_FULL_ACCESS
    );
    // The lead's workers share the checkout, so a pin there through another task or
    // the project is refused too.
    assert_eq!(
        comment(&other_target, false).unwrap_err(),
        full_access_off()
    );
    assert_eq!(
        comment(&project_target, false).unwrap_err(),
        full_access_off()
    );
    for target in [&lead_target, &other_target, &project_target] {
        assert!(comment(target, true).is_ok());
    }
    // The same holds for a full write through the checkout lock.
    assert_eq!(
        with_comment_checkout(&store, &project_target, false, true, None, |_| Ok(()))
            .unwrap_err(),
        full_access_off()
    );

    store
        .lock()
        .unwrap()
        .db
        .execute(
            "DELETE FROM architect_teams WHERE session_id=?1",
            [&lead.id],
        )
        .unwrap();
    for target in [&lead_target, &other_target, &project_target] {
        assert!(comment(target, false).is_ok());
    }
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comments_refuse_a_live_full_harness_on_an_unpublished_draft() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let base =
        std::env::temp_dir().join(format!("pandacode-design-console-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let project = store.add_project(&base).unwrap();
    let draft = store
        .create_session(&project.id, "codex", "m", "full")
        .unwrap();
    store
        .db
        .execute("UPDATE sessions SET draft=1 WHERE id=?1", [&draft.id])
        .unwrap();
    let target = Target::Project(project.id);
    let store = Mutex::new(store);
    let comment = |full| with_comment_checkout(&store, &target, full, true, None, |_| Ok(()));
    assert!(comment(false).is_ok());
    let live = crate::terminal::register_test_harness(&draft.id, "full", &base);
    assert_eq!(comment(false).unwrap_err(), full_access_off());
    assert!(comment(true).is_ok());
    {
        let _gate = crate::task_mode_gate::write();
        store
            .lock()
            .unwrap()
            .db
            .execute(
                "UPDATE sessions SET mode='ask',draft=0 WHERE id=?1",
                [&draft.id],
            )
            .unwrap();
    }
    assert_eq!(comment(false).unwrap_err(), full_access_off());
    drop(live);
    assert!(comment(false).is_ok());
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(unix)]
#[test]
fn control_comments_refuse_a_renamed_live_full_console_checkout() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let base = std::env::temp_dir().join(format!(
        "pandacode-design-console-rename-{}",
        uuid::Uuid::new_v4()
    ));
    let original = base.join("original");
    let renamed = base.join("renamed");
    std::fs::create_dir_all(&original).unwrap();
    let project = store.add_project(&original).unwrap();
    let draft = store
        .create_session(&project.id, "codex", "m", "full")
        .unwrap();
    store
        .db
        .execute("UPDATE sessions SET draft=1 WHERE id=?1", [&draft.id])
        .unwrap();
    let live = crate::terminal::register_test_harness(&draft.id, "full", &original);
    std::fs::rename(&original, &renamed).unwrap();
    let new_project = store.add_project(&renamed).unwrap();
    let target = Target::Project(new_project.id);
    let store = Mutex::new(store);
    let comment = || with_comment_checkout(&store, &target, false, true, None, |_| Ok(()));
    assert_eq!(comment().unwrap_err(), full_access_off());
    drop(live);
    assert!(comment().is_ok());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comments_skip_cloud_tasks_but_not_archived_ones() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let base =
        std::env::temp_dir().join(format!("pandacode-design-cloud-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let project = store.add_project(&base).unwrap();
    let cloud = store
        .create_session(&project.id, "codex", "m", "full")
        .unwrap();
    let target = Target::Project(project.id.clone());
    let store = Mutex::new(store);
    let allowed = |store: &Mutex<Store>| {
        with_comment_checkout(store, &target, false, true, None, |_| Ok(()))
    };
    assert_eq!(allowed(&store).unwrap_err(), full_access_off());
    // A cloud task's agent runs on its machine, not in this checkout.
    store
        .lock()
        .unwrap()
        .set_cloud_json_for_test(&cloud.id, r#"{"provider":"docker"}"#);
    assert!(allowed(&store).is_ok());
    // An archived Full-access task can be unarchived and resumed, so it still blocks.
    {
        let store = store.lock().unwrap();
        let archived = store
            .create_session(&project.id, "codex", "m", "full")
            .unwrap();
        store
            .db
            .execute("UPDATE sessions SET archived=1 WHERE id=?1", [&archived.id])
            .unwrap();
    }
    assert_eq!(allowed(&store).unwrap_err(), full_access_off());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn phone_comments_resolve_board_names_case_insensitively() {
    let base =
        std::env::temp_dir().join(format!("pandacode-design-case-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let root = base.canonicalize().unwrap();
    canvas::write(&root, "home", "<p>Home</p>").unwrap();

    // Parameter parsing preserves whether `.html` was explicitly supplied.
    assert_eq!(
        optional_artboard(&json!({"artboard": "Home"})).unwrap(),
        Some("Home".into())
    );
    assert_eq!(
        optional_artboard(&json!({"artboard": "Home.html"})).unwrap(),
        Some("Home.html".into())
    );
    assert_eq!(
        artboard_param(&json!({"artboard": "Home"}), "artboard").unwrap(),
        "Home"
    );
    assert_eq!(
        artboard_param(&json!({"artboard": "Home.html"}), "artboard").unwrap(),
        "Home.html"
    );

    // Omitting `.html` resolves case-insensitively like `design.read`.
    let pin =
        canvas::with_checkout_lock(&root, || add_pin(&root, "Home", 1.0, 2.0, "Bigger".into()))
            .unwrap();
    // The pin names the stored board, so the desktop shows it on `home.html`.
    assert_eq!(pin.artboard, "home.html");

    // Exact `.html` spelling succeeds for both `design.comment` and `design.comments`.
    let exact_pin = canvas::with_checkout_lock(&root, || {
        add_pin(&root, "home.html", 3.0, 4.0, "Tighter".into())
    })
    .unwrap();
    assert_eq!(exact_pin.artboard, "home.html");

    for requested in ["Home", "home.html"] {
        let listed = comments_on(&root, Some(requested), &Listing::default()).unwrap();
        assert_eq!(
            listed["comments"].as_array().unwrap().len(),
            2,
            "{requested}"
        );
    }

    // Explicit `.html` with mismatched case is rejected for both `design.comment` and `design.comments`.
    for mismatched in ["Home.html", "HOME.html"] {
        let pin_err = canvas::with_checkout_lock(&root, || {
            add_pin(&root, mismatched, 1.0, 2.0, "Wrong case".into())
        })
        .unwrap_err();
        assert_eq!(
            pin_err,
            format!("No artboard named {mismatched}."),
            "{mismatched}"
        );
        let list_err = comments_on(&root, Some(mismatched), &Listing::default()).unwrap_err();
        assert_eq!(
            list_err,
            format!("No artboard named {mismatched}."),
            "{mismatched}"
        );
    }

    assert_eq!(
        comments_on(&root, None, &Listing::default()).unwrap()["comments"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(canvas::with_checkout_lock(&root, || {
        add_pin(&root, "missing", 1.0, 2.0, "x".into())
    })
    .unwrap_err()
    .contains("No artboard named missing.html"));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn phone_comments_keep_emoji_presentation_selectors() {
    let base =
        std::env::temp_dir().join(format!("pandacode-design-fe0f-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let root = base.canonicalize().unwrap();
    canvas::write(&root, "home", "<p>Home</p>").unwrap();
    let text = "Love it \u{2764}\u{FE0F} \u{26A0}\u{FE0F} \u{2714}\u{FE0F} 1\u{FE0F}\u{20E3}";
    let pin =
        canvas::with_checkout_lock(&root, || add_pin(&root, "home", 1.0, 2.0, text.into()))
            .unwrap();
    assert_eq!(pin.text, text);
    let stored = canvas::comments(&root).unwrap();
    assert_eq!(stored[0].text, pin.text);
    // Other hidden characters are still refused, with the actionable message.
    let error = canvas::with_checkout_lock(&root, || {
        add_pin(&root, "home", 1.0, 2.0, "Hi\u{202E}".into())
    })
    .unwrap_err();
    assert!(error.contains("hidden or control characters"), "{error}");
    // Resolving normalizes the comment's free text the same way.
    let stale = Comment {
        text: "Fix \u{2705}\u{FE0F}".into(),
        note: Some("Done \u{2714}\u{FE0F}".into()),
        ..pin.clone()
    };
    let (next, changed, _) = with_status(&[stale], &pin.id, Status::Resolved, ConnectAccess::Full).unwrap();
    assert_eq!(changed.text, "Fix \u{2705}\u{FE0F}");
    assert_eq!(changed.note.as_deref(), Some("Done \u{2714}\u{FE0F}"));
    // Only a stray selector, which the hidden-text rule refuses, is removed.
    let stray = canvas::with_checkout_lock(&root, || {
        add_pin(&root, "home", 1.0, 2.0, "\u{FE0F}Hi \u{FE0F}".into())
    })
    .unwrap();
    assert_eq!(stray.text, "Hi ");
    assert_eq!(next[0].status, Status::Resolved);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comments_check_full_mode_architect_workers() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let base =
        std::env::temp_dir().join(format!("pandacode-design-modes-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let project = store.add_project(&base).unwrap();
    let parent = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let worker = store
        .create_session(&project.id, "codex", "m", "full")
        .unwrap();
    store.db.execute(
        "INSERT INTO architect_workers (parent_session_id, worker_id, session_id) VALUES (?1, 'worker', ?2)",
        rusqlite::params![parent.id, worker.id],
    ).unwrap();
    assert!(store
        .sessions()
        .unwrap()
        .iter()
        .all(|task| task.id != worker.id));
    let target = Target::Project(project.id);
    let store = Mutex::new(store);
    assert_eq!(
        with_comment_checkout::<()>(&store, &target, false, true, None, |_| panic!(
            "denied checkout"
        ))
        .unwrap_err(),
        full_access_off()
    );
    assert!(with_comment_checkout(&store, &target, true, true, None, |_| Ok(())).is_ok());
    std::fs::remove_dir_all(base).unwrap();
}
