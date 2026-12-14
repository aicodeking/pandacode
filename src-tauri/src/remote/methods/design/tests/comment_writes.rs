//! `design.reply` and the attempt budget of phone comment writes.
use super::*;

/// A project with a `home` board and one Full-access phone pin on it.
struct Fixture {
    root: PathBuf,
    project_id: String,
    pin: Comment,
    store: Mutex<Store>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!("pandacode-reply-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    canvas::write(&root, "home", "<main>Home</main>").unwrap();
    let pin = canvas::with_checkout_lock(&root, || add_pin(&root, "home", 3.0, 4.0, "Pin".into()))
        .unwrap();
    Fixture { root, project_id: project.id, pin, store: Mutex::new(store) }
}

impl Fixture {
    /// `design.reply` params for `text` against the comments as they are now.
    fn params(&self, text: &str) -> Value {
        let current = comments_on(&self.root, None, &Listing::default()).unwrap();
        json!({
            "projectId": self.project_id,
            "commentId": self.pin.id,
            "text": text,
            "expectedCheckout": current["checkout"],
            "expectedCommentsModified": current["commentsModified"],
        })
    }

    fn reply(&self, text: &str, host_switch: bool, device_full: bool) -> Result<Comment> {
        parse_reply_params(&self.params(text))?.save(&self.store, host_switch, device_full)
    }
}

fn author(comment: &Comment, index: usize) -> Value {
    serde_json::to_value(&comment.replies[index]).unwrap()["author"].clone()
}

/// `len` bytes of deterministic, poorly compressible printable text (no JSON escapes), so a
/// thread of such replies is as large sealed as a real long discussion.
fn noisy(len: usize, seed: u64) -> String {
    let mut state = seed.max(1);
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            match 33 + (state >> 32) as u8 % 94 {
                b'"' | b'\\' => '!',
                byte => byte as char,
            }
        })
        .collect()
}

/// A sealed `{comment}` response frame's size, as `socket.rs` measures it.
fn sealed_frame_len(result: Value) -> usize {
    use crate::remote::crypto;
    let id = "\\".repeat(200);
    let response = json!({"type": "res", "id": id, "ok": true, "result": result,
        "ts": i64::MAX, "nonce": "0".repeat(32)});
    let to = "d".repeat(200);
    let body = crypto::seal(&[0; 32], "host", &to, response.to_string().as_bytes()).unwrap();
    json!({"to": to, "ref": id, "body": body}).to_string().len()
}

#[test]
fn a_reply_to_a_long_discussion_returns_a_bounded_acknowledgment() {
    use crate::remote::socket::MAX_FRAME;
    let fixture = fixture();
    let text = |index: usize| noisy(canvas::MAX_COMMENT_BYTES - 64, 0x9E3779B9_7F4A7C15u64.wrapping_mul(index as u64 + 1));
    // A valid 75-reply discussion whose replies barely compress.
    let mut list = vec![fixture.pin.clone()];
    for index in 0..74 {
        list = with_reply(&list, &fixture.pin.id, &text(index), 1, ConnectAccess::Full)
            .unwrap()
            .0;
    }
    canvas::save_comments(&fixture.root, &list).unwrap();
    // The pre-fix acknowledgment (the whole comment) no longer fits one sealed frame.
    let full = json!({"comment": serde_json::to_value(&list[0]).unwrap()});
    assert!(sealed_frame_len(full) > MAX_FRAME);

    // The 75th reply commits and reports success with a bounded acknowledgment.
    let (index, comment) = parse_reply_params(&fixture.params(&text(74)))
        .unwrap()
        .save_attempt(&fixture.store, true, true, &Attempt::default())
        .unwrap();
    assert_eq!((index, comment.replies.len()), (0, 75));
    let ack = super::super::listing::write_ack(index, comment.clone()).unwrap();
    assert_eq!(ack["replyCount"], 75);
    assert_eq!(ack["repliesTruncated"], true);
    assert_eq!(ack["replyOffset"], ack["nextBeforeReply"]);
    let kept = ack["replies"].as_array().unwrap();
    assert!(!kept.is_empty() && kept.len() < 75);
    // The newest whole replies are kept, including the one just written, in stored order.
    assert_eq!(json!(&comment.replies[75 - kept.len()..]), json!(kept));
    assert_eq!(kept.last().unwrap()["text"], json!(text(74)));
    assert!(sealed_frame_len(json!({"comment": ack})) < MAX_FRAME);

    // A resolve of the same long thread acknowledges with the same bound.
    let (_, resolved, index) =
        with_status(&[comment], &fixture.pin.id, Status::Resolved, ConnectAccess::Full).unwrap();
    let ack = super::super::listing::write_ack(index, resolved).unwrap();
    assert_eq!(ack["replyCount"], 75);
    assert_eq!(ack["status"], "resolved");
    assert!(sealed_frame_len(json!({"comment": ack})) < MAX_FRAME);
}

#[test]
fn design_reply_is_a_registered_control_write() {
    let method = super::super::super::find("design.reply").unwrap();
    assert_eq!((method.access, method.read_only), (Access::Control, false));
    let call = parsed(
        "design.reply",
        json!({
            "projectId": "p1", "commentId": "c-1", "text": "  Looks good  ",
            "expectedCheckout": "token", "expectedCommentsModified": 7,
        }),
    )
    .unwrap();
    assert!(call.contains("AddReply") && call.contains("\"Looks good\""), "{call}");
}

#[test]
fn phone_replies_append_a_user_reply_and_return_the_comment() {
    let fixture = fixture();
    let replied = fixture.reply("Make it \u{2764}\u{FE0F} bigger", true, true).unwrap();
    assert_eq!(replied.id, fixture.pin.id);
    assert_eq!(replied.replies.len(), 1);
    assert_eq!(author(&replied, 0), "user");
    assert_eq!(serde_json::to_value(&replied.replies[0]).unwrap()["connectAccess"], "full");
    assert_eq!(replied.replies[0].text, "Make it \u{2764}\u{FE0F} bigger");
    assert!(replied.replies_trusted);
    // Status and the pin's own provenance are untouched.
    assert_eq!(replied.status, Status::Open);
    assert_eq!(replied.status_connect_access, None);
    let stored = canvas::comments(&fixture.root).unwrap();
    assert_eq!(stored, std::slice::from_ref(&replied));
    // An effective Full reply stays signed, so the pin keeps its phone access level.
    assert_eq!(stored[0].connect_access, Some(ConnectAccess::Full));
    // Replies stack in order.
    let second = fixture.reply("And bolder", true, true).unwrap();
    assert_eq!(second.replies.len(), 2);
    assert_eq!(second.replies[1].text, "And bolder");
}

#[test]
fn phone_replies_below_full_keep_their_own_signed_access() {
    for (host_switch, device_full) in [(true, false), (false, true), (false, false)] {
        let fixture = fixture();
        let replied = fixture.reply("Try blue", host_switch, device_full).unwrap();
        assert_eq!(author(&replied, 0), "user");
        assert_eq!(serde_json::to_value(&replied.replies[0]).unwrap()["connectAccess"], "control");
        assert!(replied.replies_trusted, "{host_switch} {device_full}");
        let stored = canvas::comments(&fixture.root).unwrap();
        assert_eq!(stored, std::slice::from_ref(&replied));
        assert_eq!(stored[0].connect_access, Some(ConnectAccess::Full));
        let full = fixture.reply("Confirmed", true, true).unwrap();
        assert_eq!(full.replies[0], replied.replies[0]);
        assert_eq!(serde_json::to_value(&full.replies[1]).unwrap()["connectAccess"], "full");
    }
}

#[test]
fn phone_replies_keep_signed_access_beside_unverified_file_replies() {
    let fixture = fixture();
    let mut plain = serde_json::to_value(&fixture.pin).unwrap();
    plain["replies"] = json!([
        {"id": "file", "author": "user", "text": "From the file.", "createdAt": 2},
    ]);
    std::fs::write(
        fixture.root.join(".pandacode/design/comments.json"),
        json!([plain]).to_string(),
    ).unwrap();
    let replied = fixture.reply("From the phone.", true, false).unwrap();
    assert!(!replied.replies_trusted);
    assert!(replied.origin_unknown());
    assert_eq!(serde_json::to_value(&replied.replies[1]).unwrap()["connectAccess"], "control");
    assert_eq!(canvas::comments(&fixture.root).unwrap(), [replied]);
}

#[test]
fn phone_replies_check_the_checkout_pin_and_comments_revision() {
    let fixture = fixture();
    let mut stale_checkout = fixture.params("Hi");
    stale_checkout["expectedCheckout"] = json!("stale");
    assert_eq!(
        parse_reply_params(&stale_checkout).unwrap().save(&fixture.store, true, true).unwrap_err(),
        canvas::CHECKOUT_CHANGED
    );
    let old = fixture.params("Hi");
    canvas::with_checkout_lock(&fixture.root, || {
        add_pin(&fixture.root, "home", 5.0, 6.0, "Another".into())
    })
    .unwrap();
    let changed = parse_reply_params(&old).unwrap().save(&fixture.store, true, true);
    assert!(changed.unwrap_err().contains("Comments changed"));
    let mut gone = fixture.params("Hi");
    gone["commentId"] = json!("missing-id");
    assert_eq!(
        parse_reply_params(&gone).unwrap().save(&fixture.store, true, true).unwrap_err(),
        "That comment is gone. Pull to refresh."
    );
    assert!(canvas::comments(&fixture.root).unwrap().iter().all(|c| c.replies.is_empty()));
}

#[test]
fn phone_replies_refuse_hidden_long_or_missing_text_and_old_phones() {
    let fixture = fixture();
    // Hidden characters are refused by the shared comment check and nothing is written.
    let hidden = fixture.reply("Hi\u{202E}", true, true).unwrap_err();
    assert!(hidden.contains("hidden or control characters"), "{hidden}");
    assert!(canvas::comments(&fixture.root).unwrap()[0].replies.is_empty());
    let long = "a".repeat(canvas::MAX_COMMENT_BYTES + 1);
    assert_eq!(parse_reply_params(&fixture.params(&long)).unwrap_err(), canvas::comment_too_long());
    assert!(parse_reply_params(&fixture.params("   ")).is_err());
    for field in ["expectedCheckout", "expectedCommentsModified"] {
        let mut params = fixture.params("Hi");
        params.as_object_mut().unwrap().remove(field);
        assert_eq!(parse_reply_params(&params).unwrap_err(), OUTDATED_PHONE, "{field}");
    }
    let mut bad_id = fixture.params("Hi");
    bad_id["commentId"] = json!("../x");
    assert_eq!(parse_reply_params(&bad_id).unwrap_err(), "Invalid commentId.");
}

#[test]
fn phone_replies_follow_the_resolve_access_rules() {
    let fixture = fixture();
    // A Full-mode task now shares the checkout: a device below Full is refused.
    fixture
        .store
        .lock()
        .unwrap()
        .create_session(&fixture.project_id, "codex", "m", "full")
        .unwrap();
    assert_eq!(fixture.reply("Hi", true, false).unwrap_err(), full_access_off());
    assert_eq!(fixture.reply("Hi", false, true).unwrap_err(), full_access_off());
    fixture.reply("Hi", true, true).unwrap();
    // A bot's project is refused by `projectId`, as for every design write.
    fixture
        .store
        .lock()
        .unwrap()
        .db
        .execute(
            "INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES('b','Bot',?1,'claude','sonnet','full',0,0)",
            [&fixture.project_id],
        )
        .unwrap();
    assert_eq!(fixture.reply("Hi", true, true).unwrap_err(), "That project belongs to a bot.");
}

#[test]
fn a_full_reply_thread_refuses_another_reply() {
    let mut full = comment("a", "home.html", Status::Open, 1);
    let (mut list, _, _) = with_reply(&[full.clone()], "a", "first", 1, ConnectAccess::Full).unwrap();
    while list[0].replies.len() < MAX_REPLIES {
        list = with_reply(&list, "a", "more", 1, ConnectAccess::Full).unwrap().0;
    }
    full = list[0].clone();
    assert_eq!(
        with_reply(&[full], "a", "one too many", 1, ConnectAccess::Full).unwrap_err(),
        TOO_MANY_REPLIES
    );
}

#[test]
fn replies_have_their_own_per_device_budget() {
    let budget = Mutex::new(ReplyBudget::default());
    let start = std::time::Instant::now();
    for _ in 0..REPLY_BURST {
        with_reply_budget(&budget, "phone-a", start, |_| Ok(())).unwrap();
    }
    let error = with_reply_budget(&budget, "phone-a", start, |_| -> Result<()> {
        panic!("a reply past the budget was saved")
    })
    .unwrap_err();
    assert_eq!(error, "Replying too quickly from this device. Try again in 6 s.");
    with_reply_budget(&budget, "phone-b", start, |_| Ok(())).unwrap();
}

#[test]
fn failures_under_the_checkout_lock_keep_their_token_spent() {
    let budget = Mutex::new(ResolveBudget::default());
    let start = std::time::Instant::now();
    // Failures before the lock are refunded, however many there are.
    for _ in 0..RESOLVE_BURST * 2 {
        let early = with_resolve_budget(&budget, "phone-a", start, |_| -> Result<()> {
            Err("That project belongs to a bot.".into())
        });
        assert_eq!(early.unwrap_err(), "That project belongs to a bot.");
    }
    // Failures once the lock is held are not.
    for _ in 0..RESOLVE_BURST {
        let locked = with_resolve_budget(&budget, "phone-a", start, |attempt| -> Result<()> {
            attempt.lock_taken();
            Err(full_access_off())
        });
        assert_eq!(locked.unwrap_err(), full_access_off());
    }
    let limited = with_resolve_budget(&budget, "phone-a", start, |_| Ok(())).unwrap_err();
    assert!(limited.starts_with("Changing comments too quickly"), "{limited}");
}

#[test]
fn stale_phone_checkout_attempts_spend_the_device_budget() {
    let fixture = fixture();
    let mut params = fixture.params("Hi");
    params["expectedCheckout"] = json!("stale");
    let budget = Mutex::new(ReplyBudget::default());
    let start = std::time::Instant::now();
    let reply = |device| {
        with_reply_budget(&budget, device, start, |attempt| {
            parse_reply_params(&params)?.save_attempt(&fixture.store, true, true, attempt)
        })
    };
    for _ in 0..REPLY_BURST {
        assert_eq!(reply("phone-a").unwrap_err(), canvas::CHECKOUT_CHANGED);
    }
    assert!(reply("phone-a").unwrap_err().starts_with("Replying too quickly"));
    assert_eq!(reply("phone-b").unwrap_err(), canvas::CHECKOUT_CHANGED);
    assert!(canvas::comments(&fixture.root).unwrap()[0].replies.is_empty());
}

#[test]
fn a_control_phone_cannot_probe_full_checkouts_for_free() {
    let fixture = fixture();
    fixture
        .store
        .lock()
        .unwrap()
        .create_session(&fixture.project_id, "codex", "m", "full")
        .unwrap();
    let budget = Mutex::new(ReplyBudget::default());
    let start = std::time::Instant::now();
    let attempt = || {
        with_reply_budget(&budget, "phone-a", start, |attempt| {
            parse_reply_params(&fixture.params("Hi"))?.save_attempt(&fixture.store, true, false, attempt)
        })
    };
    // Each refusal took the checkout lock and probed the Full checkouts: it costs a token.
    for _ in 0..REPLY_BURST {
        assert_eq!(attempt().unwrap_err(), full_access_off());
    }
    assert!(attempt().unwrap_err().starts_with("Replying too quickly"));
    // A failure before the lock (a home-folder or data checkout, a bot project, a vanished
    // route) is refunded: a fresh device fails the route check every time without limit.
    let gone = json!({
        "projectId": "missing-project", "commentId": "c", "text": "Hi",
        "expectedCheckout": "token", "expectedCommentsModified": 0,
    });
    for _ in 0..REPLY_BURST * 2 {
        let early = with_reply_budget(&budget, "phone-b", start, |attempt| {
            parse_reply_params(&gone)?.save_attempt(&fixture.store, true, false, attempt)
        });
        assert!(!early.unwrap_err().starts_with("Replying too quickly"));
    }
}
