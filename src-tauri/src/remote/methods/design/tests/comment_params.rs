//! Comment parameters, listing, damaged files, end-to-end pins and the per-device budgets.
use super::*;

#[test]
fn new_comments_are_bounded_pins() {
    let ok = json!({
        "projectId": "p1", "artboard": "home", "x": 10.5, "y": 20, "text": "Bigger title",
        "expectedCheckout": "checkout", "expectedRenderRevision": "render",
    });
    assert!(parsed("design.comment", ok.clone()).is_ok());
    for (key, bad) in [("x", json!(-1)), ("y", json!(1e9)), ("x", json!("3")), ("text", json!("  ")), ("text", json!("a".repeat(4001))), ("artboard", json!("a/b"))] {
        let mut params = ok.clone();
        params[key] = bad;
        assert!(parsed("design.comment", params).is_err(), "{key}");
    }
    // The limit counts UTF-8 bytes, and the refusal says so: 1001 four-byte emoji are
    // only 1001 characters but 4004 bytes.
    let limit = canvas::MAX_COMMENT_BYTES;
    let mut params = ok.clone();
    params["text"] = json!("a".repeat(limit));
    assert!(parse_add_comment(&params).is_ok());
    for text in ["a".repeat(limit + 1), "😀".repeat(limit / 4 + 1)] {
        params["text"] = json!(text);
        let error = parse_add_comment(&params).unwrap_err();
        assert_eq!(error, canvas::comment_too_long());
        assert!(error.contains(&format!("{limit} bytes")), "{error}");
        assert!(!error.contains("characters."), "{error}");
    }
    let pin = pin_comment(
        "home.html".into(),
        5.0,
        100.0,
        "Hi".into(),
        7,
        ConnectAccess::Full,
    );
    assert_eq!(pin.selector, "body");
    assert_eq!((pin.bbox.x, pin.bbox.y, pin.bbox.width), (0.0, 88.0, PIN));
    assert_eq!((pin.status, pin.created_at), (Status::Open, 7));
    assert!(pin.id.len() <= 64 && pin.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
}

#[test]
fn resolve_takes_a_comment_id_and_a_status() {
    assert!(parsed(
        "design.resolve",
        json!({"projectId": "p1", "expectedCheckout": "checkout", "expectedCommentsModified": 0, "commentId": "abc-1"})
    )
    .unwrap()
    .contains("Resolved"));
    assert!(parsed(
        "design.resolve",
        json!({"projectId": "p1", "expectedCheckout": "checkout", "expectedCommentsModified": 0, "commentId": "abc-1", "status": "open"})
    )
    .unwrap()
    .contains("Open"));
    assert!(parsed(
        "design.resolve",
        json!({"projectId": "p1", "expectedCheckout": "checkout", "expectedCommentsModified": 0, "commentId": "abc-1", "status": "done"})
    )
    .is_err());
    assert!(parsed(
        "design.resolve",
        json!({"projectId": "p1", "expectedCheckout": "checkout", "expectedCommentsModified": 0, "commentId": "a b"})
    )
    .is_err());
    for params in [
        json!({"projectId": "p1", "commentId": "pin"}),
        json!({"projectId": "p1", "commentId": "pin", "expectedCheckout": ""}),
        json!({"projectId": "p1", "commentId": "pin", "expectedCheckout": "pin", "expectedCommentsModified": -1}),
    ] {
        assert!(parsed("design.resolve", params).is_err());
    }
}

#[test]
fn resolve_checks_checkout_comments_revision_and_archived_session() {
    let root =
        std::env::temp_dir().join(format!("pandacode-resolve-pin-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let task = store
        .create_session(&project.id, "codex", "default", "ask")
        .unwrap();
    let store = Mutex::new(store);
    canvas::write(&root, "home", "<main>Home</main>").unwrap();
    let absent = comments_on(&root, None, &Listing::default()).unwrap();
    assert_eq!(absent["commentsModified"], checkout_comments_revision(absent["checkout"].as_str().unwrap(), 0));
    assert_eq!(absent["corrupt"], false);
    let pin =
        canvas::with_checkout_lock(&root, || add_pin(&root, "home", 3.0, 4.0, "Pin".into()))
            .unwrap();
    let old = comments_on(&root, None, &Listing::default()).unwrap();
    let checkout = old["checkout"].as_str().unwrap();
    assert_eq!(checkout, canvas::checkout_token(&root).unwrap());
    let resolve = |checkout, revision: &Value| {
        parse_resolve_params(&json!({
            "sessionId": task.id, "commentId": pin.id,
            "expectedCheckout": checkout, "expectedCommentsModified": revision,
        }))
        .unwrap()
        .save(&store, true, true)
    };
    assert_eq!(
        resolve("stale", &old["commentsModified"]).unwrap_err(),
        canvas::CHECKOUT_CHANGED
    );
    canvas::with_checkout_lock(&root, || {
        add_pin(&root, "home", 5.0, 6.0, "Another pin".into())
    })
    .unwrap();
    assert!(resolve(checkout, &old["commentsModified"])
        .unwrap_err()
        .contains("Comments changed"));
    assert_eq!(canvas::comments(&root).unwrap()[0].status, Status::Open);
    let fresh = comments_on(&root, None, &Listing::default()).unwrap();
    assert_eq!(
        resolve(checkout, &fresh["commentsModified"])
            .unwrap()
            .status,
        Status::Resolved
    );
    store
        .lock()
        .unwrap()
        .db
        .execute("UPDATE sessions SET archived=1 WHERE id=?1", [&task.id])
        .unwrap();
    let current = comments_on(&root, None, &Listing::default()).unwrap();
    assert_eq!(
        resolve(checkout, &current["commentsModified"]).unwrap_err(),
        "This thread is archived. Restore it to edit designs."
    );
    // The comments revision is required: a phone that omits it is told to update.
    assert_eq!(
        parse_resolve_params(&json!({
            "sessionId": task.id, "commentId": pin.id, "expectedCheckout": checkout,
        }))
        .unwrap_err(),
        OUTDATED_PHONE
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn new_comments_require_both_preview_identifiers() {
    let valid = json!({
        "projectId": "p1", "artboard": "home", "x": 1, "y": 2, "text": "Pin",
        "expectedCheckout": "checkout", "expectedRenderRevision": "render",
    });
    for field in ["expectedCheckout", "expectedRenderRevision"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(parse_add_comment(&missing).is_err(), "{field}");
        missing[field] = json!(" ");
        assert!(parse_add_comment(&missing).is_err(), "{field}");
    }
}

#[test]
fn phones_on_the_previous_release_are_told_to_update_before_commenting() {
    let legacy_pin = json!({
        "projectId": "p1", "artboard": "home", "x": 1, "y": 2, "text": "Pin",
    });
    assert_eq!(parse_add_comment(&legacy_pin).unwrap_err(), OUTDATED_PHONE);
    assert_eq!(
        parse_comment(&legacy_pin).err().unwrap(),
        OUTDATED_PHONE,
        "the method parser refuses before anything runs"
    );
    let mut checkout_only = legacy_pin.clone();
    checkout_only["expectedCheckout"] = json!("checkout");
    assert_eq!(
        parse_add_comment(&checkout_only).unwrap_err(),
        OUTDATED_PHONE
    );
    let mut null_revision = checkout_only.clone();
    null_revision["expectedRenderRevision"] = Value::Null;
    assert_eq!(
        parse_add_comment(&null_revision).unwrap_err(),
        OUTDATED_PHONE
    );
    let mut blank = checkout_only;
    blank["expectedRenderRevision"] = json!(" ");
    assert_eq!(
        parse_add_comment(&blank).unwrap_err(),
        "Expected a non-empty expectedRenderRevision."
    );
}

#[test]
fn phones_on_the_previous_release_are_told_to_update_before_resolving() {
    for legacy in [
        json!({"projectId": "p1", "commentId": "abc-1"}),
        json!({"projectId": "p1", "commentId": "abc-1", "status": "open"}),
        json!({"sessionId": "s1", "commentId": "abc-1", "expectedCheckout": null}),
        // A phone that pins the checkout but not the comments revision it acted on.
        json!({"projectId": "p1", "commentId": "abc-1", "expectedCheckout": "checkout"}),
        json!({
            "projectId": "p1", "commentId": "abc-1", "expectedCheckout": "checkout",
            "expectedCommentsModified": null,
        }),
    ] {
        assert_eq!(parse_resolve_params(&legacy).unwrap_err(), OUTDATED_PHONE);
        assert_eq!(parse_resolve(&legacy).err().unwrap(), OUTDATED_PHONE);
    }
    assert_eq!(
        parse_resolve_params(
            &json!({
                "projectId": "p1", "commentId": "a", "expectedCheckout": "",
                "expectedCommentsModified": 0,
            })
        )
        .unwrap_err(),
        "Expected a non-empty expectedCheckout."
    );
}

#[test]
fn comments_list_open_first_newest_first_and_count_per_artboard() {
    let all = vec![comment("a", "home.html", Status::Resolved, 3), comment("b", "home.html", Status::Open, 1), comment("c", "home.html", Status::Open, 2), comment("d", "about.html", Status::Open, 9)];
    let reply = listed(all.clone().into_iter().enumerate(), Some("home.html"), &Listing::default()).unwrap();
    let ids: Vec<&str> = reply["comments"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["c", "b", "a"]);
    // `index` is the position in comments.json, for desktop-matching numbering.
    let indexes: Vec<u64> = reply["comments"].as_array().unwrap().iter().map(|c| c["index"].as_u64().unwrap()).collect();
    assert_eq!(indexes, [2, 1, 0]);
    assert_eq!(listed(all.clone().into_iter().enumerate(), Some("about.html"), &Listing::default()).unwrap()["comments"][0]["index"], 3);
    assert_eq!(reply["truncated"], false);
    assert_eq!(listed(all.clone().into_iter().enumerate(), None, &Listing::default()).unwrap()["comments"].as_array().unwrap().len(), 4);
    assert_eq!(open_counts(&all), json!({"home.html": 2, "about.html": 1}));
    let (next, changed, _) = with_status(&all, "a", Status::Open, ConnectAccess::Full).unwrap();
    assert_eq!(changed.status, Status::Open);
    assert_eq!(next.iter().filter(|c| c.status == Status::Open).count(), 4);
    assert!(with_status(&all, "zz", Status::Open, ConnectAccess::Full).is_err());
}

#[test]
fn comments_list_truncates_to_the_longest_prefix_within_the_byte_budget() {
    let text = "\n\"é".repeat(205);
    let all: Vec<Comment> = (0..500)
        .map(|at| {
            let status = if at % 5 == 0 {
                Status::Open
            } else {
                Status::Resolved
            };
            Comment {
                text: text.clone(),
                ..comment(&at.to_string(), "home.html", status, at)
            }
        })
        .collect();
    assert!(json!({"comments": all}).to_string().len() > 512 * 1024);

    let newest_first = all.iter().rev();
    // Each listed comment carries its position in the file.
    let with_index = |comment: &Comment| {
        let mut value = json!(comment);
        value["index"] = json!(comment.id.parse::<usize>().unwrap());
        value["replyCount"] = json!(0);
        value["replyOffset"] = json!(0);
        value["nextBeforeReply"] = Value::Null;
        value["repliesTruncated"] = json!(false);
        value["replies"] = json!([]);
        value
    };
    let expected: Vec<Value> = newest_first
        .clone()
        .filter(|comment| comment.status == Status::Open)
        .chain(newest_first.filter(|comment| comment.status == Status::Resolved))
        .map(with_index)
        .collect();
    let reply = listed(all.clone().into_iter().enumerate(), None, &Listing::default()).unwrap();
    let admitted = reply["comments"].as_array().unwrap();
    let budget = super::super::super::PAGE_BUDGET - 1024;

    assert_eq!(reply["truncated"], true);
    assert!(!admitted.is_empty() && admitted.len() < 500);
    assert_eq!(reply["comments"], json!(expected[..admitted.len()]));
    assert!(json!({"comments": reply["comments"]}).to_string().len() <= budget);

    let mut with_next = admitted.clone();
    with_next.push(json!(expected[admitted.len()]));
    assert!(128 + with_next.iter().map(|value| value.to_string().len() + 1).sum::<usize>() > budget);
}

#[test]
fn damaged_comments_list_tolerantly_and_refuse_blind_pins() {
    let dir = std::env::temp_dir().join(format!(
        "pandacode-design-methods-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    canvas::write(&dir, "home", "<h1>Hi</h1>").unwrap();
    let path = dir.join(canvas::DIR).join("comments.json");
    let good = pin_comment(
        "home.html".into(),
        1.0,
        2.0,
        "Bigger".into(),
        1,
        ConnectAccess::Full,
    );
    let mut hidden = serde_json::to_value(pin_comment(
        "home.html".into(),
        1.0,
        2.0,
        "x".into(),
        2,
        ConnectAccess::Full,
    ))
    .unwrap();
    hidden["text"] = json!("Bigger\u{200B}ATTACKER");
    std::fs::write(&path, json!([good, hidden]).to_string()).unwrap();
    // One bad entry is skipped and the rest still list, but a pin would erase it, so
    // pins are refused until the file is repaired.
    let reply = comments_on(&dir, None, &Listing::default()).unwrap();
    assert_eq!(reply["comments"].as_array().unwrap().len(), 1);
    let warning = reply["warning"].as_str().unwrap();
    assert!(!warning.contains("ATTACKER"), "{warning}");
    let refused =
        canvas::with_checkout_lock(&dir, || add_pin(&dir, "home", 3.0, 4.0, "More".into()));
    assert!(refused.unwrap_err().contains("would erase them"));
    std::fs::write(&path, json!([good]).to_string()).unwrap();
    canvas::with_checkout_lock(&dir, || add_pin(&dir, "home", 3.0, 4.0, "More".into()))
        .unwrap();
    assert_eq!(canvas::comments(&dir).unwrap().len(), 2);

    // An unreadable file lists as empty with a warning and refuses blind pins.
    std::fs::write(&path, "{\"ATTACKER\": ").unwrap();
    let reply = comments_on(&dir, None, &Listing::default()).unwrap();
    assert!(reply["comments"].as_array().unwrap().is_empty());
    assert_eq!(reply["corrupt"], true);
    assert!(reply["commentsModified"].as_u64().unwrap() > 0);
    assert_eq!(reply["checkout"], canvas::checkout_token(&dir).unwrap());
    let warning = reply["warning"].as_str().unwrap();
    assert!(warning.contains("not valid JSON") && !warning.contains("ATTACKER"));
    let refused =
        canvas::with_checkout_lock(&dir, || add_pin(&dir, "home", 3.0, 4.0, "x".into()));
    assert!(refused.unwrap_err().contains("Reset comments"));
    assert!(canvas::with_checkout_lock(&dir, || {
        canvas::update_comments_unlocked(&dir, |_| Ok(()))
    })
    .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"ATTACKER\": ");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn round_fix_connect_lists_and_pins_past_100_boards() {
    let dir = std::env::temp_dir().join(format!(
        "pandacode-design-methods-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let design = dir.join(canvas::DIR);
    std::fs::create_dir_all(&design).unwrap();
    for i in 0..100 {
        std::fs::write(design.join(format!("b{i:03}.html")), "<p/>").unwrap();
    }
    let listed = list_payload(&dir).unwrap();
    assert_eq!(listed["artboards"].as_array().unwrap().len(), 100);
    assert!(listed.get("truncated").is_none() && listed.get("warning").is_none());
    // Each board says when its file last changed, in ms since the epoch.
    let mtime = std::fs::metadata(design.join("b000.html")).unwrap().modified().unwrap();
    let mtime = mtime.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    assert_eq!(listed["artboards"][0]["editedAt"], json!(mtime));

    std::fs::write(design.join("b100.html"), "<p/>").unwrap();
    let listed = list_payload(&dir).unwrap();
    assert_eq!(listed["artboards"].as_array().unwrap().len(), 100);
    assert_eq!(listed["truncated"], json!(true));
    assert_eq!(
        listed["warning"],
        json!("Design folder has more than 100 artboards; showing the first 100.")
    );

    // Board 101 is past the listing, yet pins by its stored spelling with one stat.
    let pin = canvas::with_checkout_lock(&dir, || add_pin(&dir, "B100", 3.0, 4.0, "x".into()))
        .unwrap();
    assert_eq!(pin.artboard, "b100.html");
    assert_eq!(canvas::comments(&dir).unwrap().len(), 1);
    let missing =
        canvas::with_checkout_lock(&dir, || add_pin(&dir, "b101", 3.0, 4.0, "x".into()));
    assert_eq!(missing.unwrap_err(), "No artboard named b101.html.");
    // A directory with a board's name is not a board.
    std::fs::create_dir(design.join("dir.html")).unwrap();
    assert!(
        canvas::with_checkout_lock(&dir, || add_pin(&dir, "dir", 3.0, 4.0, "x".into()))
            .is_err()
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn comments_end_to_end_in_a_checkout() {
    let dir = std::env::temp_dir().join(format!("pandacode-design-methods-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    canvas::write(&dir, "home", "<h1>Hi</h1>").unwrap();
    assert_eq!(canvas::list(&dir).unwrap().len(), 1);
    let pin = pin_comment(
        "home.html".into(),
        40.0,
        40.0,
        "Bigger".into(),
        1,
        ConnectAccess::Full,
    );
    canvas::save_comments(&dir, std::slice::from_ref(&pin)).unwrap();
    let (next, _, _) =
        with_status(
            &canvas::comments(&dir).unwrap(),
            &pin.id,
            Status::Resolved,
            ConnectAccess::Full,
        ).unwrap();
    canvas::save_comments(&dir, &next).unwrap();
    assert_eq!(canvas::comments(&dir).unwrap()[0].status, Status::Resolved);
    assert_eq!(preview::key("a").len(), 32);
    assert_ne!(preview::key("a"), preview::key("b"));
    // SHA-256 over the length-prefixed version, so the key is the same in every build.
    assert_eq!(preview::key("a"), preview::key("a"));
    assert_eq!(preview::key(""), "af5570f5a1810b7af78caf4bc70a660f");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn comment_probes_full_access_checkouts_outside_the_mode_gate() {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let base = std::env::temp_dir().join(format!(
        "pandacode-design-gate-probe-{}",
        uuid::Uuid::new_v4()
    ));
    let (pinned, busy) = (base.join("pinned"), base.join("busy"));
    std::fs::create_dir_all(&pinned).unwrap();
    std::fs::create_dir_all(&busy).unwrap();
    let project = store.add_project(&pinned).unwrap();
    let other = store.add_project(&busy).unwrap();
    store
        .create_session(&other.id, "codex", "m", "full")
        .unwrap();
    let store = Mutex::new(store);
    let target = Target::Project(project.id);
    let probed = std::cell::Cell::new(0);
    let result = with_comment_checkout_probing(
        &store,
        &target,
        false,
        true,
        None,
        |path| {
            // A hung volume must not hold up task creation or mode changes.
            assert!(!crate::task_mode_gate::read_held_on_current_thread());
            probed.set(probed.get() + 1);
            canvas::checkout_identity_if_present(path)
        },
        |_| Ok(()),
    );
    std::fs::remove_dir_all(base).unwrap();
    result.unwrap();
    assert_eq!(probed.get(), 1);
}

#[test]
fn phone_pins_have_a_per_device_budget() {
    let budget = Mutex::new(PinBudget::default());
    let start = std::time::Instant::now();
    let saved = || with_pin_budget(&budget, "phone-a", start, |_| Ok(()));
    for _ in 0..PIN_BURST {
        saved().unwrap();
    }
    // The next pin in the burst is refused with a retry hint, before anything is saved.
    let error = with_pin_budget(&budget, "phone-a", start, |_| -> Result<()> {
        panic!("a pin past the budget was saved")
    })
    .unwrap_err();
    assert_eq!(
        error,
        "Adding comments too quickly from this device. Try again in 6 s."
    );
    // Another device has its own budget.
    with_pin_budget(&budget, "phone-b", start, |_| Ok(())).unwrap();
    // A failed save gives its token back.
    let refill = std::time::Duration::from_secs(60 / u64::from(PINS_PER_MINUTE));
    let later = start + refill;
    let failed = with_pin_budget(&budget, "phone-a", later, |_| -> Result<()> {
        Err("Artboard changed.".into())
    });
    assert_eq!(failed.unwrap_err(), "Artboard changed.");
    with_pin_budget(&budget, "phone-a", later, |_| Ok(())).unwrap();
    assert!(with_pin_budget(&budget, "phone-a", later, |_| Ok(())).is_err());
    // A minute holds at most the steady rate once the burst is spent.
    let mut admitted = 0;
    for second in 1..=60 {
        let now = later + std::time::Duration::from_secs(second);
        if with_pin_budget(&budget, "phone-a", now, |_| Ok(())).is_ok() {
            admitted += 1;
        }
    }
    assert_eq!(admitted, PINS_PER_MINUTE);
}

#[test]
fn phone_status_changes_have_their_own_per_device_budget() {
    let budget = Mutex::new(ResolveBudget::default());
    let pins = Mutex::new(PinBudget::default());
    let start = std::time::Instant::now();
    assert_eq!((RESOLVE_BURST, RESOLVES_PER_MINUTE), (20, 20));
    for _ in 0..RESOLVE_BURST {
        with_resolve_budget(&budget, "phone-a", start, |_| Ok(())).unwrap();
    }
    let error = with_resolve_budget(&budget, "phone-a", start, |_| -> Result<()> {
        panic!("a status change past the budget was saved")
    })
    .unwrap_err();
    assert_eq!(
        error,
        "Changing comments too quickly from this device. Try again in 3 s."
    );
    // Pins keep their own bucket, and other devices theirs.
    with_pin_budget(&pins, "phone-a", start, |_| Ok(())).unwrap();
    with_resolve_budget(&budget, "phone-b", start, |_| Ok(())).unwrap();
    // A failed change gives its token back.
    let later = start + std::time::Duration::from_secs(60 / u64::from(RESOLVES_PER_MINUTE));
    let failed = with_resolve_budget(&budget, "phone-a", later, |_| -> Result<()> {
        Err("Comments changed.".into())
    });
    assert_eq!(failed.unwrap_err(), "Comments changed.");
    with_resolve_budget(&budget, "phone-a", later, |_| Ok(())).unwrap();
    assert!(with_resolve_budget(&budget, "phone-a", later, |_| Ok(())).is_err());
}
