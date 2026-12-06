//! Phone pins and status changes: recorded access levels, the root rule and the
//! checkout and preview revisions they are pinned to.
use super::*;

#[test]
fn phone_pins_record_the_device_access_level() {
    let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let store = Mutex::new(store);
    canvas::write(&root, "home", "<p>Home</p>").unwrap();
    let snapshot = canvas::preview_snapshot(&root, "home.html").unwrap();
    let params = json!({
        "projectId": project.id,
        "artboard": "home.html",
        "text": "Pin",
        "x": 1,
        "y": 2,
        "expectedCheckout": snapshot.checkout_id,
        "expectedRenderRevision": preview::revision_for_test(&root, "home.html", preview::Options::default()),
    });
    let save = |device_full| {
        parse_add_comment(&params)
            .unwrap()
            .save(&store, true, device_full)
    };
    let control = save(false).unwrap();
    let full = save(true).unwrap();
    assert_eq!(control.connect_access, Some(ConnectAccess::Control));
    assert_eq!(full.connect_access, Some(ConnectAccess::Full));
    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(canvas::DIR).join("comments.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored[0]["connectAccess"], "control");
    assert_eq!(stored[1]["connectAccess"], "full");
    assert!(control.unconfirmed_phone_pin() && !full.unconfirmed_phone_pin());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn phone_pins_and_status_changes_record_control_with_the_full_access_switch_off() {
    let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let store = Mutex::new(store);
    canvas::write(&root, "home", "<p>Home</p>").unwrap();
    let snapshot = canvas::preview_snapshot(&root, "home.html").unwrap();
    let params = json!({
        "projectId": project.id,
        "artboard": "home.html",
        "text": "Pin",
        "x": 1,
        "y": 2,
        "expectedCheckout": snapshot.checkout_id,
        "expectedRenderRevision": preview::revision_for_test(&root, "home.html", preview::Options::default()),
    });
    // A Full device while the host's Full-access switch is off acts at Control.
    let pinned = parse_add_comment(&params)
        .unwrap()
        .save(&store, false, true)
        .unwrap();
    assert_eq!(pinned.connect_access, Some(ConnectAccess::Control));
    assert!(pinned.unconfirmed_phone_pin());
    let resolve = |status: &str, host_switch, device_full| {
        let expected_checkout = canvas::preview_snapshot(&root, "home.html")
            .unwrap()
            .checkout_id;
        parse_resolve_params(&json!({
            "projectId": project.id,
            "commentId": pinned.id,
            "status": status,
            "expectedCheckout": expected_checkout,
            "expectedCommentsModified": comments_on(&root, None, &Listing::default()).unwrap()["commentsModified"],
        }))
        .unwrap()
        .save(&store, host_switch, device_full)
        .unwrap()
    };
    let resolved = resolve("resolved", false, true);
    assert_eq!(resolved.status_connect_access, Some(ConnectAccess::Control));
    let reopened = resolve("open", false, true);
    assert_eq!(reopened.status_connect_access, Some(ConnectAccess::Control));
    // Switch on and a Full device: Full.
    let full = resolve("resolved", true, true);
    assert_eq!(full.status_connect_access, Some(ConnectAccess::Full));
    assert_eq!(effective_access(false, true), ConnectAccess::Control);
    assert_eq!(effective_access(true, false), ConnectAccess::Control);
    assert_eq!(effective_access(true, true), ConnectAccess::Full);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn devices_below_full_are_refused_in_full_checkouts_even_with_the_switch_on() {
    let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let ask = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    canvas::write(&root, "home", "<p>Home</p>").unwrap();
    let snapshot = canvas::preview_snapshot(&root, "home.html").unwrap();
    let pin = json!({
        "sessionId": ask.id,
        "artboard": "home.html",
        "text": "Pin",
        "x": 1,
        "y": 2,
        "expectedCheckout": snapshot.checkout_id,
        "expectedRenderRevision": preview::revision_for_test(&root, "home.html", preview::Options::default()),
    });
    let store = Mutex::new(store);
    // Without a Full-access agent in the checkout, a Control device may pin.
    let control = parse_add_comment(&pin).unwrap().save(&store, true, false).unwrap();
    // A Full-mode task now shares the checkout.
    store
        .lock()
        .unwrap()
        .create_session(&project.id, "codex", "m", "full")
        .unwrap();
    let add = |device_full| parse_add_comment(&pin).unwrap().save(&store, true, device_full);
    // The host switch is on, but the device is below Full: refused, as with it off.
    assert_eq!(add(false).unwrap_err(), full_access_off());
    // A Full device with the switch on may still pin.
    add(true).unwrap();
    // Status changes follow the same rule.
    let resolve = |device_full| {
        let expected_checkout = canvas::preview_snapshot(&root, "home.html")
            .unwrap()
            .checkout_id;
        parse_resolve_params(&json!({
            "sessionId": ask.id,
            "commentId": control.id,
            "status": "resolved",
            "expectedCheckout": expected_checkout,
            "expectedCommentsModified": comments_on(&root, None, &Listing::default()).unwrap()["commentsModified"],
        }))
        .unwrap()
        .save(&store, true, device_full)
    };
    assert_eq!(resolve(false).unwrap_err(), full_access_off());
    assert_eq!(
        resolve(true).unwrap().status_connect_access,
        Some(ConnectAccess::Full)
    );
    assert!(comment_full_access(true, true));
    assert!(!comment_full_access(true, false));
    assert!(!comment_full_access(false, true));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn phone_status_changes_record_the_device_access_level() {
    let desktop = Comment {
        connect_access: None,
        ..comment("a", "home.html", Status::Resolved, 1)
    };
    assert_eq!(desktop.status_connect_access, None);
    let (_, reopened, _) = with_status(
        std::slice::from_ref(&desktop),
        "a",
        Status::Open,
        ConnectAccess::Control,
    )
    .unwrap();
    assert_eq!(reopened.status_connect_access, Some(ConnectAccess::Control));
    // A desktop-authored comment a Control phone reopened is unconfirmed feedback.
    assert!(reopened.unconfirmed_phone_reopen() && !reopened.unconfirmed_phone_pin());
    let (_, full, _) = with_status(&[desktop], "a", Status::Open, ConnectAccess::Full).unwrap();
    assert!(!full.unconfirmed_phone_reopen());
    let stored = serde_json::to_value(&reopened).unwrap();
    assert_eq!(stored["statusConnectAccess"], "control");
}

#[test]
fn devices_below_full_cannot_reach_a_home_folder_project() {
    use super::super::super::files::HOME_ROOT_REFUSED;
    let store = Store::open(Path::new(":memory:")).unwrap();
    // The file system root holds the home folder, as a project at the home folder does.
    let home = store.add_project(Path::new("/")).unwrap();
    let target = Target::Project(home.id.clone());
    let read = || stored_from(&store, &target).unwrap().1;
    for reply in [
        budgeted_reply(false, "home-root-test", || Ok(read()), list_payload),
        budgeted_reply(false, "home-root-test", || Ok(read()), |root| comments_on(root, None, &Listing::default())),
    ] {
        assert_eq!(reply.unwrap_err(), HOME_ROOT_REFUSED);
    }
    let store = Mutex::new(store);
    let pin = json!({
        "projectId": home.id,
        "artboard": "home.html",
        "text": "Pin",
        "x": 1,
        "y": 2,
        "expectedCheckout": "checkout",
        "expectedRenderRevision": "revision",
    });
    let added = parse_add_comment(&pin).unwrap().save(&store, true, false);
    assert_eq!(added.unwrap_err(), HOME_ROOT_REFUSED);
    let resolve = json!({
        "projectId": home.id,
        "commentId": "c1",
        "expectedCheckout": "checkout",
        "expectedCommentsModified": 0,
    });
    let resolved = parse_resolve_params(&resolve)
        .unwrap()
        .save(&store, true, false);
    assert_eq!(resolved.unwrap_err(), HOME_ROOT_REFUSED);
    // Every phone read path checks the root before reading.
    let source = include_str!("../../design.rs");
    let body = &source[source.find("fn reply(self, full: bool").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap_or(body.len())];
    assert!(body.contains("allow_root(root, full)?"));
    for method in [
        "impl Run for Read",
        "impl Run for List",
        "impl Run for Preview",
        "impl Run for Comments",
    ] {
        let body = &source[source.find(method).unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        assert!(body.contains("reply(full,"), "{method}");
    }
    // A project elsewhere stays readable below Full.
    let dir =
        std::env::temp_dir().join(format!("pandacode-design-root-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let project = store.lock().unwrap().add_project(&dir).unwrap();
    let target = Target::Project(project.id);
    let read = stored_from(&store.lock().unwrap(), &target).unwrap().1;
    assert!(read.reply(false, list_payload).is_ok());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn phone_pins_require_the_current_checkout_and_board_revision() {
    let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let head = root.join(".git/HEAD");
    std::fs::write(&head, "ref: refs/heads/original\n").unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let store = Mutex::new(store);
    canvas::write(&root, "home", "<p>Before</p>").unwrap();
    let snapshot = canvas::preview_snapshot(&root, "home.html").unwrap();
    let params = json!({
        "projectId": project.id,
        "artboard": "home.html",
        "text": "Place this pin",
        "x": 1,
        "y": 2,
        "expectedCheckout": snapshot.checkout_id,
        "expectedModified": snapshot.artboard_modified,
        "expectedRenderRevision": preview::revision_for_test(&root, "home.html", preview::Options::default()),
    });
    let save = || parse_add_comment(&params).unwrap().save(&store, true, true);
    assert_eq!(save().unwrap().artboard, "home.html");
    let path = root.join(canvas::DIR).join("comments.json");
    let pins = std::fs::read(&path).unwrap();

    std::fs::write(&head, "ref: refs/heads/other\n").unwrap();
    assert_eq!(save().unwrap_err(), canvas::CHECKOUT_CHANGED);
    assert_eq!(std::fs::read(&path).unwrap(), pins);

    std::fs::write(&head, "ref: refs/heads/original\n").unwrap();
    canvas::write(&root, "home", "<p>After</p>").unwrap();
    assert!(save().unwrap_err().contains("changed since the preview"));
    assert_eq!(std::fs::read(&path).unwrap(), pins);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn phone_pins_require_current_preview_layout_and_token_revisions() {
    let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let store = Mutex::new(store);
    canvas::write(&root, "home", "<p>Same HTML</p>").unwrap();
    canvas::system_save(&root, canvas::DesignTokens::default(), "Rules").unwrap();
    let folder = root.join(canvas::DIR);
    let placement = |width, theme| {
        std::fs::write(
            folder.join("canvas.json"),
            json!({"boards":{"home.html":{"x":0,"y":0,"width":width,"theme":theme}}})
                .to_string(),
        )
        .unwrap();
    };
    placement(390, "dark");
    let defaults = preview::Options::default();
    let overrides = serde_json::from_value(json!({"width": 520, "theme": "light"})).unwrap();
    let params = |options| {
        json!({
            "projectId": project.id,
            "artboard": "home.html",
            "text": "Place this pin",
            "x": 1,
            "y": 2,
            "expectedCheckout": canvas::checkout_token(&root).unwrap(),
            "expectedRenderRevision": preview::revision_for_test(&root, "home.html", options),
        })
    };
    let save = |params| parse_add_comment(params).unwrap().save(&store, true, true);
    let unchanged = params(defaults);
    assert_eq!(save(&unchanged).unwrap().artboard, "home.html");
    let overridden = params(overrides);
    let comments = folder.join("comments.json");
    let pins = std::fs::read(&comments).unwrap();
    let stale =
        "This artboard layout changed since the preview was rendered. Refresh before pinning.";

    placement(500, "dark");
    assert_eq!(save(&unchanged).unwrap_err(), stale);
    let after_width = params(defaults);
    placement(500, "light");
    assert_eq!(save(&after_width).unwrap_err(), stale);
    assert_eq!(std::fs::read(&comments).unwrap(), pins);
    // Explicit preview dimensions and theme still render the same inputs.
    assert!(save(&overridden).is_ok());

    let pins = std::fs::read(&comments).unwrap();
    let before_json = params(defaults);
    let tokens = folder.join("tokens.json");
    let mut json: Value = serde_json::from_slice(&std::fs::read(&tokens).unwrap()).unwrap();
    json["name"] = json!("New tokens");
    std::fs::write(tokens, json.to_string()).unwrap();
    assert_eq!(save(&before_json).unwrap_err(), stale);
    let before_css = params(defaults);
    std::fs::write(folder.join("tokens.css"), ":root { --test: #fff; }").unwrap();
    assert_eq!(save(&before_css).unwrap_err(), stale);
    assert_eq!(std::fs::read(&comments).unwrap(), pins);
    assert!(save(&params(defaults)).is_ok());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn control_comments_check_forks_sharing_the_same_worktree() {
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let base = std::env::temp_dir().join(format!("pandacode-design-modes-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let project = store.add_project(&base).unwrap();
    let worktree = base.join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    canvas::register_test_worktree(&base, &worktree);
    let ask = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let worktree = store
        .create_worktree_session_on(&ask, &worktree, None)
        .unwrap();
    let target = Target::Task(worktree.id);
    let store = Mutex::new(store);
    // The Store lock is released before the checkout work runs.
    assert!(
        with_comment_checkout(&store, &target, false, true, None, |_| {
            assert!(store.try_lock().is_ok(), "Store held during checkout work");
            Ok(())
        })
        .is_ok()
    );
    {
        let store = store.lock().unwrap();
        let fork = store
            .create_session(&project.id, "codex", "m", "full")
            .unwrap();
        store
            .db
            .execute(
                "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                rusqlite::params![worktree.worktree_path, fork.id],
            )
            .unwrap();
    }
    assert_eq!(
        with_comment_checkout::<()>(&store, &target, false, true, None, |_| panic!(
            "denied checkout"
        ))
        .unwrap_err(),
        full_access_off()
    );
    assert!(with_comment_checkout(&store, &target, true, true, None, |_| Ok(())).is_ok());
    assert!(with_comment_checkout(
        &store,
        &Target::Project(project.id),
        false,
        true,
        None,
        |_| Ok(())
    )
    .is_ok());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn control_comment_refuses_full_mode_change_before_commit() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let root = std::env::temp_dir().join(format!(
        "pandacode-design-mode-race-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&root).unwrap();
    let project = store.add_project(&root).unwrap();
    let task = store
        .create_session(&project.id, "codex", "m", "ask")
        .unwrap();
    let store = Mutex::new(store);
    let target = Target::Task(task.id.clone());
    let initial = std::cell::Cell::new(true);
    let authorize = || {
        let authorized =
            authorize_comment(&store, &target, false, canvas::checkout_identity_if_present);
        if initial.replace(false) {
            assert!(authorized.is_ok());
            let _mode = crate::task_mode_gate::write();
            store
                .lock()
                .unwrap()
                .update(&task.id, None, None, None, Some("full".into()), None)
                .unwrap();
        }
        authorized
    };
    let result = with_comment_checkout_using::<()>(authorize, |_| {
        panic!("unauthorized comment committed")
    });
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(result.unwrap_err(), full_access_off());
}

#[cfg(unix)]
#[test]
fn control_comment_reopens_a_checkout_replaced_before_or_after_locking() {
    let base = std::env::temp_dir().join(format!(
        "pandacode-design-path-race-{}",
        uuid::Uuid::new_v4()
    ));
    for phase in ["before-lock", "after-lock"] {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let root = base.join(phase).join("checkout");
        std::fs::create_dir_all(&root).unwrap();
        let project = store.add_project(&root).unwrap();
        let store = Mutex::new(store);
        let target = Target::Project(project.id);
        let initial = std::cell::Cell::new(true);
        let replace_checkout = || {
            std::fs::rename(&root, root.with_file_name("original")).unwrap();
            std::fs::create_dir(&root).unwrap();
        };
        let authorize = || {
            let first = initial.replace(false);
            if !first && phase == "after-lock" {
                // Commit authorization runs with the original descriptor pinned.
                replace_checkout();
            }
            let authorized =
                authorize_comment(&store, &target, false, canvas::checkout_identity_if_present);
            if first && phase == "before-lock" {
                assert!(authorized.is_ok());
                replace_checkout();
            }
            authorized
        };
        let result = with_comment_checkout_using::<()>(authorize, |_| {
            panic!("comment committed after checkout replacement ({phase})")
        });
        assert_eq!(
            result.unwrap_err(),
            "Design checkout changed. Reload before editing.",
            "{phase}"
        );
    }
    std::fs::remove_dir_all(base).unwrap();
}
