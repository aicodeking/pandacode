//! Undo of a comment delete puts the comment back in place, and the webview can never mint
//! phone or agent provenance through a restore or a full save; plus the agent tools'
//! resolve guard, status filter, screenshot gate and the bot gate's folder probe.
use super::*;

fn phone_pin(root: &Path, id: &str, access: ConnectAccess) -> Comment {
    with_checkout_lock(root, || {
        add_comment_unlocked(root, "home", |_| Ok(()), |artboard| {
            Ok(Comment {
                origin: None,
                connect_access: Some(access),
                artboard,
                ..comment(id)
            })
        })
    })
    .unwrap()
}

fn ids(root: &Path) -> Vec<String> {
    comments(root).unwrap().into_iter().map(|c| c.id).collect()
}

fn delete_pin(root: &Path, id: &str) -> DeletedComment {
    mutate_comment(root, CommentMutation::Delete { id: id.into() })
        .unwrap()
        .unwrap()
}

fn restore(comment: DeletedComment) -> CommentMutation {
    CommentMutation::Restore {
        comment,
        index: None,
        restore_token: None,
        original_artboard: None,
        expected_board_modified: None,
    }
}

#[test]
fn undo_of_a_delete_restores_the_comment_in_place_with_its_provenance() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    save_comments(&t.0, &[comment("first")]).unwrap();
    let phone = phone_pin(&t.0, "phone", ConnectAccess::Control);
    mutate_comment(
        &t.0,
        CommentMutation::Add {
            comment: comment("last"),
            expected_board_modified: None,
            expected_canvas_modified: None,
            expected_system_modified: None,
        },
    )
    .unwrap();
    assert_eq!(ids(&t.0), ["first", "phone", "last"]);

    let deleted = delete_pin(&t.0, "phone");
    assert_eq!(deleted.index, Some(1));
    assert!(deleted.restore_token.is_some());
    assert_eq!(deleted.comment, phone);
    assert_eq!(ids(&t.0), ["first", "last"]);

    // The Studio sends the Delete result back unchanged, as JSON, as the Restore's comment.
    let wire = serde_json::to_value(&deleted).unwrap();
    assert_eq!(wire["index"], 1);
    assert!(wire["restoreToken"].is_string());
    assert_eq!(wire["connectAccess"], "control");
    mutate_comment(
        &t.0,
        serde_json::from_value(json!({"kind": "restore", "comment": wire})).unwrap(),
    )
    .unwrap();
    // Comment numbers (1 + index) are the same as before the delete.
    assert_eq!(ids(&t.0), ["first", "phone", "last"]);
    let restored = comments(&t.0).unwrap().remove(1);
    assert_eq!(restored, phone);
    assert!(restored.unconfirmed_phone_pin());
}

#[test]
fn restore_accepts_index_and_token_beside_the_comment_and_clamps_the_index() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    save_comments(&t.0, &[comment("a"), comment("b"), comment("c")]).unwrap();
    let deleted = delete_pin(&t.0, "c");
    assert_eq!(deleted.index, Some(2));
    delete_pin(&t.0, "b");
    // The list shrank meanwhile: the comment goes to the end rather than failing.
    let DeletedComment {
        comment,
        index,
        restore_token,
    } = deleted;
    mutate_comment(
        &t.0,
        CommentMutation::Restore {
            comment: comment.into(),
            index,
            restore_token,
            original_artboard: None,
            expected_board_modified: None,
        },
    )
    .unwrap();
    assert_eq!(ids(&t.0), ["a", "c"]);
    // A mutation-level index wins over one inside the comment.
    let mut nested = delete_pin(&t.0, "c");
    nested.index = Some(5);
    mutate_comment(
        &t.0,
        CommentMutation::Restore {
            comment: nested,
            index: Some(0),
            restore_token: None,
            original_artboard: None,
            expected_board_modified: None,
        },
    )
    .unwrap();
    assert_eq!(ids(&t.0), ["c", "a"]);
}

#[test]
fn a_restore_without_a_valid_token_is_the_desktops() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    phone_pin(&t.0, "phone", ConnectAccess::Control);
    let deleted = delete_pin(&t.0, "phone");

    // No token at all: a webview-made comment claiming a Full phone and an agent origin.
    let forged = Comment {
        origin: Some(CommentOrigin::Agent),
        connect_access: Some(ConnectAccess::Full),
        status_connect_access: Some(ConnectAccess::Full),
        ..comment("forged")
    };
    mutate_comment(&t.0, restore(forged.into())).unwrap();
    // A real token, but the access level upgraded from Control to Full.
    let upgraded = DeletedComment {
        comment: Comment {
            connect_access: Some(ConnectAccess::Full),
            ..deleted.comment.clone()
        },
        ..deleted.clone()
    };
    mutate_comment(&t.0, restore(upgraded)).unwrap();
    // A token from another comment's delete.
    let other = DeletedComment {
        comment: Comment {
            connect_access: Some(ConnectAccess::Full),
            ..comment("other")
        },
        ..deleted
    };
    mutate_comment(&t.0, restore(other)).unwrap();

    let listed = comments(&t.0).unwrap();
    assert_eq!(listed.len(), 3);
    for comment in &listed {
        assert_eq!(comment.origin, Some(CommentOrigin::Desktop), "{}", comment.id);
        assert_eq!(comment.connect_access, None, "{}", comment.id);
        assert_eq!(comment.status_connect_access, None, "{}", comment.id);
    }
    // A stored signature is never a restore token.
    let stored = stored_entries(&t.0);
    let sig = stored[0]["provenanceSig"].as_str().unwrap().to_owned();
    let pin = phone_pin(&t.0, "pin2", ConnectAccess::Control);
    let mut deleted = delete_pin(&t.0, "pin2");
    deleted.restore_token = Some(sig);
    mutate_comment(&t.0, restore(deleted)).unwrap();
    let back = comments(&t.0).unwrap().pop().unwrap();
    assert_eq!(back.id, pin.id);
    assert_eq!(back.connect_access, None);
    assert_eq!(back.origin, Some(CommentOrigin::Desktop));
}

#[test]
fn a_restore_token_from_another_checkout_does_not_verify() {
    let (a, b) = (checkout(), checkout());
    for root in [&a.0, &b.0] {
        write(root, "home.html", "<p>Home</p>").unwrap();
    }
    phone_pin(&a.0, "phone", ConnectAccess::Control);
    let deleted = delete_pin(&a.0, "phone");
    mutate_comment(&b.0, restore(deleted)).unwrap();
    let copied = comments(&b.0).unwrap().remove(0);
    assert_eq!(copied.connect_access, None);
    assert_eq!(copied.origin, Some(CommentOrigin::Desktop));
}

#[test]
fn restoring_to_an_unrelated_board_does_not_preserve_provenance() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    write(&t.0, "other.html", "<p>Other</p>").unwrap();
    phone_pin(&t.0, "phone", ConnectAccess::Full);
    let mut deleted = delete_pin(&t.0, "phone");
    deleted.comment.artboard = "other.html".into();
    let token = deleted.restore_token.clone().unwrap();

    // Neither the valid token nor a forged claim proves the boards are related.
    let (tag, _) = token.split_once('.').unwrap();
    for token in [token.clone(), format!("{tag}.{}", u64::MAX)] {
        mutate_comment(
            &t.0,
            CommentMutation::Restore {
                comment: deleted.clone(),
                index: None,
                restore_token: Some(token),
                original_artboard: Some("home.html".into()),
                expected_board_modified: None,
            },
        )
        .unwrap();
        let restored = delete_pin(&t.0, "phone").comment;
        assert_eq!(restored.origin, Some(CommentOrigin::Desktop));
        assert_eq!(restored.connect_access, None);
    }
}

#[test]
fn a_recorded_board_rename_restores_phone_provenance_but_a_replacement_does_not() {
    let t = checkout();
    let original = write(&t.0, "home.html", "<p>Home</p>").unwrap();
    let pin = phone_pin(&t.0, "phone", ConnectAccess::Control);
    let mut deleted = delete_pin(&t.0, "phone");
    // A committed rename records the board's identity chain for undo tokens itself.
    let middle = rename(&t.0, "home.html", "middle", original.modified).unwrap();
    rename(&t.0, "middle.html", "landing", middle.modified).unwrap();

    deleted.comment.artboard = "landing.html".into();
    let restore_renamed = || CommentMutation::Restore {
        comment: deleted.clone(),
        index: None,
        restore_token: None,
        original_artboard: Some("home.html".into()),
        expected_board_modified: None,
    };
    mutate_comment(&t.0, restore_renamed()).unwrap();
    let back = delete_pin(&t.0, "phone").comment;
    assert_eq!(back, Comment { artboard: "landing.html".into(), ..pin });

    write(&t.0, "landing.html", "<p>Unrelated replacement</p>").unwrap();
    mutate_comment(&t.0, restore_renamed()).unwrap();
    let copied = delete_pin(&t.0, "phone").comment;
    assert_eq!(copied.origin, None);
    assert_eq!(copied.connect_access, Some(ConnectAccess::Control));

    // Reusing the old name after the rename cannot revive the original direct token.
    write(&t.0, "home.html", "<p>Another unrelated board</p>").unwrap();
    deleted.comment.artboard = "home.html".into();
    mutate_comment(&t.0, restore(deleted)).unwrap();
    let copied = comments(&t.0).unwrap().remove(0);
    assert_eq!(copied.origin, None);
    assert_eq!(copied.connect_access, Some(ConnectAccess::Control));
}

#[test]
fn same_name_board_replacement_downgrades_restored_pin_provenance() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    phone_pin(&t.0, "phone", ConnectAccess::Full);
    let deleted = delete_pin(&t.0, "phone");

    let board = t.0.join(DIR).join("home.html");
    fs::rename(&board, t.0.join("original.html")).unwrap();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    mutate_comment(&t.0, restore(deleted)).unwrap();

    let restored = comments(&t.0).unwrap().remove(0);
    assert_eq!(restored.origin, None);
    assert_eq!(restored.connect_access, Some(ConnectAccess::Control));
}

#[test]
fn undoing_an_html_edit_and_a_pin_delete_keeps_the_phone_pin_unconfirmed() {
    let t = checkout();
    let html = "<p>Home</p>";
    let board = write(&t.0, "home.html", html).unwrap();
    phone_pin(&t.0, "phone", ConnectAccess::Control);
    let deleted = delete_pin(&t.0, "phone");
    let write_revision = |html, revision| {
        with_checkout_lock(&t.0, || {
            write_ui_checked_unlocked(
                &t.0, "home.html", html, Some(revision), None, None, None, None,
            )
        })
        .unwrap()
    };
    let edited = write_revision("<p>Edited</p>", board.modified);
    write_revision(html, edited.modified);
    mutate_comment(&t.0, restore(deleted)).unwrap();

    let listed = tool(&t.0, "pandacode_design_comments", &json!({})).unwrap();
    assert_eq!(listed["comments"][0]["connectAccess"], "control");
    assert_eq!(listed["comments"][0]["unconfirmedPhonePin"], true);
    assert!(listed["comments"][0].get("origin").is_none());
}

#[test]
fn studio_full_save_downgrades_phone_provenance_when_any_pin_target_field_changes() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    write(&t.0, "other.html", "<p>Other</p>").unwrap();
    type TargetEdit = (&'static str, fn(&mut Comment));
    let edits: [TargetEdit; 6] = [
        ("artboard", |pin| pin.artboard = "other.html".into()),
        ("selector", |pin| pin.selector = "#other".into()),
        ("x", |pin| pin.bbox.x += 1.0),
        ("y", |pin| pin.bbox.y += 1.0),
        ("width", |pin| pin.bbox.width += 1.0),
        ("height", |pin| pin.bbox.height += 1.0),
    ];
    for (field, edit) in edits {
        let mut pin = phone_pin(&t.0, field, ConnectAccess::Full);
        edit(&mut pin);
        save_comments(&t.0, &[pin.clone()]).unwrap();
        let saved = comments(&t.0).unwrap().remove(0);
        assert_eq!(saved.connect_access, None, "{field}");
        assert_eq!(saved.origin, Some(CommentOrigin::Desktop), "{field}");
        assert_eq!(saved.artboard, pin.artboard, "{field}");
        assert_eq!(saved.selector, pin.selector, "{field}");
        assert_eq!(saved.bbox, pin.bbox, "{field}");
    }
}

#[test]
fn full_saves_never_mint_provenance_for_new_or_stored_comments() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    let phone = phone_pin(&t.0, "phone", ConnectAccess::Control);
    // A new id claiming a Full phone (pin and status change) and an agent origin.
    let forged_new = Comment {
        origin: Some(CommentOrigin::Agent),
        connect_access: Some(ConnectAccess::Full),
        status_connect_access: Some(ConnectAccess::Full),
        ..comment("new")
    };
    // The stored phone pin, upgraded to Full and claimed as the desktop's.
    let upgraded = Comment {
        origin: Some(CommentOrigin::Desktop),
        connect_access: Some(ConnectAccess::Full),
        status_connect_access: Some(ConnectAccess::Full),
        ..phone.clone()
    };
    save_comments(&t.0, &[upgraded, forged_new]).unwrap();
    let listed = comments(&t.0).unwrap();
    assert_eq!(listed[0], phone, "a stored comment keeps its stored provenance");
    assert_eq!(listed[1].origin, Some(CommentOrigin::Desktop));
    assert_eq!(listed[1].connect_access, None);
    assert_eq!(listed[1].status_connect_access, None);
}

#[test]
fn desktop_comment_writes_cannot_mint_verified_agent_or_phone_replies() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    let agent_reply = CommentReply {
        id: "reply".into(),
        author: ReplyAuthor::Agent,
        text: "Original".into(),
        created_at: 2,
        connect_access: None,
    };
    let forged = |id| Comment {
        replies: vec![CommentReply {
            connect_access: Some(ConnectAccess::Full),
            ..agent_reply.clone()
        }],
        ..comment(id)
    };
    save_comments(&t.0, &[forged("save")]).unwrap();
    mutate_comment(
        &t.0,
        CommentMutation::Add {
            comment: forged("add"),
            expected_board_modified: None,
            expected_canvas_modified: None,
            expected_system_modified: None,
        },
    )
    .unwrap();
    mutate_comment(&t.0, restore(forged("restore").into())).unwrap();
    let mut saved = comments(&t.0).unwrap();
    for pin in &saved {
        assert!(pin.replies_trusted, "{}", pin.id);
        assert_eq!(pin.replies[0].author, ReplyAuthor::User, "{}", pin.id);
        assert_eq!(pin.replies[0].connect_access, None, "{}", pin.id);
    }

    // A host-authored reply survives an unchanged save and a valid undo.
    with_checkout_lock(&t.0, || {
        update_comments_unlocked(&t.0, |current| {
            current[0].replies[0] = agent_reply.clone();
            Ok(())
        })
    })
    .unwrap();
    saved = comments(&t.0).unwrap();
    save_comments(&t.0, &saved).unwrap();
    let deleted = delete_pin(&t.0, "save");
    mutate_comment(&t.0, restore(deleted)).unwrap();
    saved = comments(&t.0).unwrap();
    assert!(saved[0].replies_trusted);
    assert_eq!(saved[0].replies[0], agent_reply);

    // The webview can change the text, but it then speaks as the desktop user.
    saved[0].replies.push(agent_reply.clone());
    saved[0].replies.push(agent_reply);
    saved[0].replies[0].text = "Edited".into();
    save_comments(&t.0, &saved).unwrap();
    let saved = comments(&t.0).unwrap().remove(0);
    assert_eq!(saved.replies[0].author, ReplyAuthor::User);
    assert_eq!(saved.replies[0].text, "Edited");
    assert_eq!(saved.replies[1].author, ReplyAuthor::Agent);
    assert_eq!(saved.replies[2].author, ReplyAuthor::User);
}

#[test]
fn a_desktop_text_edit_replaces_phone_pin_attribution_but_a_status_edit_keeps_it() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    let mut pin = phone_pin(&t.0, "phone", ConnectAccess::Control);
    pin.status = Status::Resolved;
    save_comments(&t.0, &[pin]).unwrap();
    let mut pin = comments(&t.0).unwrap().remove(0);
    assert_eq!(pin.status, Status::Resolved);
    assert_eq!(pin.origin, None);
    assert_eq!(pin.connect_access, Some(ConnectAccess::Control));

    pin.text = "Rewritten on desktop".into();
    save_comments(&t.0, &[pin]).unwrap();
    let pin = comments(&t.0).unwrap().remove(0);
    assert_eq!(pin.origin, Some(CommentOrigin::Desktop));
    assert_eq!(pin.connect_access, None);
    assert_eq!(pin.text, "Rewritten on desktop");
}

fn stored_entries(root: &Path) -> Vec<Value> {
    serde_json::from_str(&fs::read_to_string(root.join(DIR).join(COMMENTS)).unwrap()).unwrap()
}

#[test]
fn agent_resolve_honours_expected_checkout() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    save_comments(&t.0, &[comment("pin")]).unwrap();
    let before = fs::read(t.0.join(DIR).join(COMMENTS)).unwrap();
    let stale = tool(
        &t.0,
        "pandacode_design_resolve",
        &json!({"id": "pin", "expected_checkout": "another-checkout"}),
    )
    .unwrap_err();
    assert_eq!(stale, CHECKOUT_CHANGED);
    assert_eq!(fs::read(t.0.join(DIR).join(COMMENTS)).unwrap(), before);
    let current = checkout_token(&t.0).unwrap();
    let resolved = tool(
        &t.0,
        "pandacode_design_resolve",
        &json!({"id": "pin", "expected_checkout": current}),
    )
    .unwrap();
    assert_eq!(resolved["resolved"]["status"], "resolved");
    // The guard is in the resolve tool's schema, as for write and patch.
    let catalog = catalog();
    let resolve = catalog
        .iter()
        .find(|tool| tool["name"] == "pandacode_design_resolve")
        .unwrap();
    assert!(resolve["inputSchema"]["properties"]["expected_checkout"].is_object());
    validate(
        "pandacode_design_resolve",
        &json!({"id": "pin", "expected_checkout": "x"}),
    )
    .unwrap();
}

#[test]
fn agent_comments_refuse_an_unknown_status() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    save_comments(&t.0, &[comment("open")]).unwrap();
    for status in ["done", "Resolved", "closed"] {
        assert_eq!(
            tool(&t.0, "pandacode_design_comments", &json!({"status": status})).unwrap_err(),
            UNKNOWN_COMMENT_STATUS,
            "{status}"
        );
    }
    for (status, count) in [("open", 1), ("resolved", 0), ("all", 1)] {
        let listed = tool(&t.0, "pandacode_design_comments", &json!({"status": status})).unwrap();
        assert_eq!(listed["comments"].as_array().unwrap().len(), count, "{status}");
    }
}

#[test]
fn agent_comment_indexes_span_boards_and_statuses() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    write(&t.0, "other.html", "<p>Other</p>").unwrap();
    let resolved = Comment { status: Status::Resolved, ..comment("resolved") };
    let other = Comment { artboard: "other.html".into(), ..comment("other") };
    save_comments(&t.0, &[resolved, other, comment("home")]).unwrap();

    let open = tool(&t.0, "pandacode_design_comments", &json!({})).unwrap();
    assert_eq!(open["comments"].as_array().unwrap().len(), 2);
    assert_eq!(open["comments"][0]["id"], "other");
    assert_eq!(open["comments"][0]["index"], 1);
    assert_eq!(open["comments"][1]["id"], "home");
    assert_eq!(open["comments"][1]["index"], 2);
    assert_eq!(open["comments"][1]["number"], 3);
    let resolved = tool(&t.0, "pandacode_design_comments", &json!({"status": "resolved"})).unwrap();
    assert_eq!(resolved["comments"][0]["index"], 0);
}

#[test]
fn bots_below_full_are_not_offered_or_allowed_screenshots() {
    let names = |tools: DesignTools| -> Vec<String> {
        catalog_for(tools)
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let screenshot = "pandacode_design_screenshot".to_owned();
    assert!(names(DesignTools::Full).contains(&screenshot));
    assert!(names(DesignTools::ReadOnly).contains(&screenshot));
    let bot = names(DesignTools::ReadOnlyWithoutScreenshots);
    assert!(!bot.contains(&screenshot), "{bot:?}");
    assert!(!bot.contains(&"pandacode_design_write".to_owned()), "{bot:?}");
    assert!(bot.contains(&"pandacode_design_inspect".to_owned()), "{bot:?}");
    // A harness that calls it anyway is refused before any render or budget is spent.
    let session = format!("bot-{}", uuid::Uuid::new_v4().simple());
    assert_eq!(
        screenshot_gate(DesignTools::ReadOnlyWithoutScreenshots, &session).unwrap_err(),
        SCREENSHOTS_WITHHELD
    );
}

#[test]
fn agent_screenshots_spend_a_per_session_budget() {
    let session = format!("agent-{}", uuid::Uuid::new_v4().simple());
    for _ in 0..screenshot_budget::BURST {
        screenshot_gate(DesignTools::Full, &session).unwrap();
    }
    let refused = screenshot_gate(DesignTools::Full, &session).unwrap_err();
    assert!(refused.starts_with("Design screenshots are rate-limited"), "{refused}");
    // Another thread keeps its own budget.
    let other = format!("agent-{}", uuid::Uuid::new_v4().simple());
    screenshot_gate(DesignTools::ReadOnly, &other).unwrap();
}

#[cfg(unix)]
#[test]
fn the_bot_gate_probe_never_follows_a_linked_design_folder() {
    let (t, elsewhere) = (checkout(), checkout());
    assert!(!has_design_folder(&t.0));
    // A linked `.pandacode` holding a real `design` folder does not count.
    fs::create_dir_all(elsewhere.0.join("design")).unwrap();
    std::os::unix::fs::symlink(&elsewhere.0, t.0.join(".pandacode")).unwrap();
    assert!(t.0.join(DIR).is_dir(), "the link resolves when followed");
    assert!(!has_design_folder(&t.0));
    // Nor does a real `.pandacode` whose `design` is a link.
    fs::remove_file(t.0.join(".pandacode")).unwrap();
    fs::create_dir(t.0.join(".pandacode")).unwrap();
    std::os::unix::fs::symlink(elsewhere.0.join("design"), t.0.join(DIR)).unwrap();
    assert!(!has_design_folder(&t.0));
    // A real folder does.
    fs::remove_file(t.0.join(DIR)).unwrap();
    fs::create_dir(t.0.join(DIR)).unwrap();
    assert!(has_design_folder(&t.0));
}

#[test]
fn restore_takes_index_and_restore_token_as_siblings_of_kind_and_comment() {
    let t = checkout();
    write(&t.0, "home.html", "<p>Home</p>").unwrap();
    save_comments(&t.0, &[comment("first")]).unwrap();
    let phone = phone_pin(&t.0, "phone", ConnectAccess::Control);
    save_comments(&t.0, &[comment("first"), phone.clone(), comment("last")]).unwrap();
    // The Delete result is the comment's own fields plus `index` and `restoreToken`.
    let deleted = serde_json::to_value(delete_pin(&t.0, "phone")).unwrap();
    let (index, token) = (deleted["index"].clone(), deleted["restoreToken"].clone());
    assert_eq!(index, 1);
    let mut bare = deleted.clone();
    bare.as_object_mut().unwrap().remove("index");
    bare.as_object_mut().unwrap().remove("restoreToken");
    assert_eq!(serde_json::from_value::<Comment>(bare.clone()).unwrap(), phone);
    mutate_comment(
        &t.0,
        serde_json::from_value(json!({
            "kind": "restore", "comment": bare, "index": index, "restoreToken": token,
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ids(&t.0), ["first", "phone", "last"]);
    assert_eq!(comments(&t.0).unwrap()[1], phone);
}
