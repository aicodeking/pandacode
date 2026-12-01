//! Tests for `relay_connect.rs`.
use super::*;

#[test]
fn endpoints_are_checked_before_any_connection() {
    let (relay, build) = parse_endpoint(json!({"kind": "url", "url": "pandaos.example"})).unwrap();
    assert_eq!((build.relay.as_str(), relay.via()), ("https://pandaos.example", "https"));
    let (relay, build) = parse_endpoint(json!({"kind": "ssh", "host": " box.example ", "user": "panda", "port": 22})).unwrap();
    assert_eq!((relay.via(), build.tunnel.unwrap().host.as_str()), ("ssh", "box.example"));
    assert_eq!(address(&relay.endpoint), "panda@box.example:22");
    assert_eq!(display_name(&relay), "box.example");
    for bad in [
        json!({"kind": "url", "url": "http://pandaos.example"}),
        json!({"kind": "url", "url": "https://me:pw@pandaos.example"}),
        json!({"kind": "url", "url": "javascript:alert(1)"}),
        json!({"kind": "ssh", "host": "-oProxyCommand=sh", "user": "panda", "port": 22}),
        json!({"kind": "ssh", "host": "box.example", "user": "panda", "port": 0}),
        json!({"kind": "telnet", "host": "box.example"}),
        json!("https://pandaos.example"),
    ] {
        assert!(parse_endpoint(bad.clone()).is_err(), "{bad}");
    }
}

#[test]
fn the_start_reply_carries_the_attempt_the_device_key_and_the_relay_id_label() {
    let id = "0123456789abcdef0123456789abcdef";
    let info = auth::RelayInfo { name: "Lab".into(), id: id.into(), fingerprint: auth::relay_fingerprint(id), proof_key: None };
    let device = auth::key_fingerprint_text("3fa91c07d2b64e58a1e07c94b25d3f66");
    let started = Started {
        attempt_id: "a1",
        request_id: "r1",
        url: "http://127.0.0.1:5/connect?request=r1",
        expires_in: 600,
        name: "Lab",
        via: "ssh",
        codeless: true,
        confirmation: Some("K7Q-4XM"),
        device_fingerprint: &device,
        device_name: "Work Mac",
        in_tab: false,
    };
    let reply = start_reply(&started, &info, true);
    assert_eq!(reply["openInTab"], false);
    assert_eq!(reply["deviceFingerprint"].as_str(), Some("3FA9 1C07 D2B6 4E58 A1E0 7C94 B25D 3F66"));
    assert_eq!(reply["deviceName"].as_str(), Some("Work Mac"));
    assert_eq!((reply["relayId"].as_str(), reply["fingerprint"].as_str()), (Some(id), Some(info.fingerprint.as_str())));
    assert_eq!((reply["requestId"].as_str(), reply["via"].as_str(), reply["opened"].as_bool()), (Some("r1"), Some("ssh"), Some(true)));
    assert_eq!((reply["attemptId"].as_str(), reply["codeless"].as_bool()), (Some("a1"), Some(true)));
    assert_eq!(reply["confirmation"].as_str(), Some("K7Q-4XM"), "the dialog shows what the page asks for");
    let https = start_reply(&Started { via: "https", codeless: false, confirmation: None, ..started }, &info, false);
    assert!(https["confirmation"].is_null());
    let tab = start_reply(&Started { in_tab: true, ..started }, &info, false);
    assert_eq!((tab["openInTab"].as_bool(), tab["opened"].as_bool()), (Some(true), Some(false)), "a tab opens the page itself");
}

#[test]
fn the_finish_reply_names_the_server_host_and_whether_control_was_granted() {
    let status = json!({"signedIn": true, "relay": {"kind": "pandaos"}});
    let host = auth::ServerHost { id: "0b5c0000-0000-4000-8000-000000000001".into(), name: "pandaos-box".into(), granted: true };
    let reply = finish_reply(status.clone(), Some(&host));
    assert_eq!(reply["signedIn"], true, "still the status");
    assert_eq!(reply["serverHost"], json!({"id": host.id, "name": "pandaos-box", "granted": true}));
    assert!(finish_reply(status, None)["serverHost"].is_null());
}

fn ssh_target(host: &str) -> config::SshTarget {
    config::SshTarget { host: host.into(), user: "panda".into(), port: 22, socket: None }
}

fn pending(request_id: &str) -> Pending {
    let target = ssh_target("box.example");
    let relay = config::RelayOverride { name: "Lab".into(), endpoint: config::Endpoint::Ssh(target.clone()) };
    let build = config::Build { relay: "http://127.0.0.1".into(), auth: config::Auth::Pairing, tunnel: Some(target), host_socket: None };
    Pending { relay, build, pairing: auth::Pairing::for_test(request_id), device_id: "d1".into(), _forward: None }
}

/// The reviewed race: cancel while starting, Switch again, then the first start (or its
/// cancel) lands. The stale calls change nothing; the new attempt keeps its pairing and tunnel.
#[test]
fn a_stale_start_or_cancel_never_touches_the_new_attempt() {
    let mut inner = super::super::Inner::default();
    let (old, new) = (ssh_target("old.example"), ssh_target("new.example"));
    begin(&mut inner, "a1", Some(old.clone()));
    assert!(end(&mut inner, "a1"), "Cancel while starting");
    begin(&mut inner, "a2", Some(new.clone()));
    // The first start finishes late: it may not install its pairing, and its cancel is ignored.
    assert!(install(&mut inner, "a1", pending("r1")).is_err());
    assert!(!end(&mut inner, "a1"), "a stale cancel is ignored");
    assert!(is_current(&inner, "a2"));
    assert_eq!(keep_tunnels(&inner, None), std::slice::from_ref(&new), "the new attempt keeps its tunnel; the old one's goes");
    assert!(install(&mut inner, "a2", pending("r2")).is_ok());
    assert!(install(&mut inner, "a2", pending("r3")).is_err(), "one pairing per attempt");
    let (taken, _cancelled) = take_pending(&mut inner, "a2").unwrap();
    assert_eq!(taken.pairing.request_id, "r2");
    assert_eq!(take_pending(&mut inner, "a1").err().as_deref(), Some(CANCELLED), "a stale finish is refused");
    let active = ssh_target("active.example");
    assert_eq!(keep_tunnels(&inner, Some(active.clone())), [active, new]);
}

/// A cancelled https attempt hands back its pairing to withdraw at the relay (its page stays
/// reachable there); an SSH one has none (its page closes with the attempt); a stale id, none.
#[test]
fn a_cancel_withdraws_only_a_current_https_pairing() {
    let mut inner = super::super::Inner::default();
    begin(&mut inner, "a1", None);
    let mut https = pending("r1");
    https.build = config::Build { relay: "https://relay.example.com".into(), auth: config::Auth::Pairing, tunnel: None, host_socket: None };
    assert!(install(&mut inner, "a1", https).is_ok());
    assert!(matches!(end_cancelled(&mut inner, "a0"), (false, None)), "a stale cancel withdraws nothing");
    let (ended, withdraw) = end_cancelled(&mut inner, "a1");
    assert!(ended);
    let (build, pairing) = withdraw.expect("the https pairing is withdrawn");
    assert_eq!((build.relay.as_str(), pairing.request_id.as_str()), ("https://relay.example.com", "r1"));
    assert!(inner.relay_attempt.is_none());
    begin(&mut inner, "a2", Some(ssh_target("box.example")));
    assert!(install(&mut inner, "a2", pending("r2")).is_ok());
    let (_pending, _cancelled) = take_pending(&mut inner, "a2").unwrap();
    assert!(matches!(end_cancelled(&mut inner, "a2"), (true, None)), "over SSH the page closes with the attempt");
}

/// The reviewed gap: a cancel that lands while the relay is starting an https pairing finds nothing
/// to withdraw; the start, refused by `install`, hands its pairing back to be withdrawn at the relay.
#[test]
fn a_cancel_during_start_still_withdraws_the_https_pairing() {
    let mut inner = super::super::Inner::default();
    begin(&mut inner, "a1", None);
    assert!(matches!(end_cancelled(&mut inner, "a1"), (true, None)), "nothing installed yet to withdraw");
    let mut https = pending("r1");
    https.build = config::Build { relay: "https://relay.example.com".into(), auth: config::Auth::Pairing, tunnel: None, host_socket: None };
    let refused = install(&mut inner, "a1", https).expect_err("the cancelled attempt refuses the pairing");
    let (build, pairing) = orphaned(refused).expect("an https pairing is withdrawn");
    assert_eq!((build.relay.as_str(), pairing.request_id.as_str()), ("https://relay.example.com", "r1"));
    // Over SSH the page closes with the tunnel: nothing to withdraw.
    begin(&mut inner, "a2", Some(ssh_target("box.example")));
    end(&mut inner, "a2");
    assert!(orphaned(install(&mut inner, "a2", pending("r2")).expect_err("a2 was cancelled")).is_none());
}

/// End to end against a relay mock: the cancel during start reaches `POST /v1/pair/cancel` with the verifier.
#[tokio::test]
async fn withdraw_sends_the_cancel_with_the_verifier() {
    let (relay, seen) = crate::cloud::http::mock::serve(|request, _| match request.path.as_str() {
        "/v1/pair/cancel" => (200, r#"{"ok":true}"#.to_owned()),
        _ => (404, r#"{"error":"not found"}"#.to_owned()),
    });
    let build = config::Build { relay, auth: config::Auth::Pairing, tunnel: None, host_socket: None };
    withdraw(&build, &auth::Pairing::for_test("r1")).await;
    let seen = seen.lock().unwrap();
    let cancel = seen.iter().find(|request| request.path == "/v1/pair/cancel").expect("the relay was asked to cancel");
    let body: Value = serde_json::from_str(&cancel.body).unwrap();
    assert_eq!(body["requestId"], "r1");
    assert_eq!(body["verifier"].as_str().map(str::len), Some(43));
}

/// `relayConnecting` covers the whole attempt, including the browser wait (finish holds the
/// pairing then), and a newer start cancels the older attempt's poll.
#[test]
fn an_attempt_stays_connecting_while_finish_waits() {
    let mut inner = super::super::Inner::default();
    begin(&mut inner, "a1", None);
    assert!(inner.relay_attempt.is_some(), "connecting while the relay is checked");
    assert!(install(&mut inner, "a1", pending("r1")).is_ok());
    let (_pending, mut cancelled) = take_pending(&mut inner, "a1").unwrap();
    assert!(inner.relay_attempt.is_some(), "still connecting while the browser approves");
    assert!(matches!(cancelled.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)));
    begin(&mut inner, "a2", None);
    assert!(matches!(cancelled.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed)), "the old poll ends");
    assert!(!end(&mut inner, "a1"));
    assert!(end(&mut inner, "a2"));
    assert!(inner.relay_attempt.is_none() && inner.pairing_cancel.is_none());
}

/// The reviewed race: finish checked the attempt was current, then awaited the switch; a cancel
/// landing during that await was ignored. The attempt is re-checked (and ended) after the switch;
/// a cancelled one rolls the switch back to the previous relay, sign-in, device id and links.
#[test]
fn a_cancel_during_the_switch_rolls_it_back() {
    let account = |id: &str| config::Account { id: id.into(), login: id.into(), avatar_url: String::new() };
    let settings = config::Settings { account: Some(account("github:1")), device_id: "d0".into(), ..Default::default() };
    let mut inner = super::super::Inner { token: Some("old-token".into()), settings, ..Default::default() };
    let link = config::Link { access: config::Access::Ask, at: 1, key: "k".into(), name: "Mac".into() };
    inner.settings.links.insert("peer".into(), link);
    let before = (inner.token.clone(), inner.settings.clone());

    begin(&mut inner, "a1", Some(ssh_target("box.example")));
    assert!(install(&mut inner, "a1", pending("r1")).is_ok());
    let (_pending, _cancelled) = take_pending(&mut inner, "a1").unwrap();
    assert!(is_current(&inner, "a1"), "approved while current: finish starts the switch");
    let new_relay = config::RelayOverride { name: "Lab".into(), endpoint: config::Endpoint::Ssh(ssh_target("box.example")) };
    let signed_in = SignedIn { token: "new-token".into(), account: account("local:abc"), device_id: "d1".into() };
    let previous = swap(&mut inner, Some(new_relay.clone()), Some(signed_in));
    assert_eq!((inner.token.as_deref(), inner.settings.device_id.as_str()), (Some("new-token"), "d1"));
    assert_eq!(inner.settings.relay.as_ref(), Some(&new_relay));
    assert!(inner.settings.links.is_empty(), "the old account's links went with the switch");

    // The cancel lands while the switch awaits (tunnels, socket): it ends the attempt.
    let (ended, _) = end_cancelled(&mut inner, "a1");
    assert!(ended);
    // The re-check after the switch finds it gone: roll back.
    assert!(!end(&mut inner, "a1"));
    restore(&mut inner, &previous);
    assert_eq!((inner.token.clone(), inner.settings.clone()), before, "the previous relay and sign-in are back");
    assert!(inner.relay_attempt.is_none());

    // Not cancelled: the re-check ends the attempt and keeps the switch.
    begin(&mut inner, "a2", None);
    let signed_in = SignedIn { token: "new-token".into(), account: account("local:abc"), device_id: "d1".into() };
    let previous = swap(&mut inner, Some(new_relay.clone()), Some(signed_in));
    assert!(end(&mut inner, "a2"), "kept");
    assert_eq!(inner.token.as_deref(), Some("new-token"));
    assert_eq!(previous.signed_in().map(|s| s.token), Some("old-token".to_owned()), "what sign_out_old removes at the old relay");

    // Rolling back to a signed-out state stays signed out.
    let mut out = super::super::Inner { settings: config::Settings { device_id: "d0".into(), ..Default::default() }, ..Default::default() };
    let previous = swap(&mut out, Some(new_relay), Some(SignedIn { token: "t".into(), account: account("local:abc"), device_id: "d1".into() }));
    restore(&mut out, &previous);
    assert_eq!((out.token.as_deref(), out.settings.account.as_ref(), out.settings.device_id.as_str(), out.settings.relay.as_ref()), (None, None, "d0", None));
}

#[test]
fn attempt_ids_are_short_and_plain() {
    assert!(valid_attempt_id("pandaos-lw3k2-0a9f").is_ok());
    for bad in ["", "a b", "x;y", &"a".repeat(65), "ü"] {
        assert!(valid_attempt_id(bad).is_err(), "{bad}");
    }
}

#[test]
fn code_files_hold_one_short_code() {
    let dir = std::env::temp_dir().join(format!("pandacode-pair-code-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("code");
    std::fs::write(&path, "ABCDE-FGHJK\n").unwrap();
    assert_eq!(read_code_file(&path).unwrap(), "ABCDE-FGHJK");
    std::fs::write(&path, "not a code at all").unwrap();
    assert!(read_code_file(&path).is_err());
    std::fs::write(&path, "A".repeat(5000)).unwrap();
    assert!(read_code_file(&path).unwrap_err().contains("too large"));
    assert!(read_code_file(&dir.join("missing")).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

fn token_for(dev: &str) -> String {
    use base64::Engine;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("{}.{}", engine.encode(format!(r#"{{"acct":"pandaos:1","dev":"{dev}","iat":1,"exp":9999999999}}"#)), engine.encode([7u8; 32]))
}

/// `serve --sign-in --pair-code-file`: the code enrolls at a PandaOS relay, a 409 becomes
/// a new device, and the sign-in is the same as GitHub's on disk.
#[test]
fn headless_code_pairing_enrolls_with_a_pandaos_relay() {
    let dir = std::env::temp_dir().join(format!("pandacode-headless-code-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = config::load(&dir).device_id;
    let taken = first.clone();
    let (relay, seen) = crate::cloud::http::mock::serve(move |request, _| {
        let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
        let dev = body["device"]["id"].as_str().unwrap_or_default().to_owned();
        match (request.path.as_str(), body["code"].as_str()) {
            ("/v1/auth/code", Some("ABCDE-FGHJK")) if dev != taken => (200, json!({"token": token_for(&dev), "account": {"id": "pandaos:1", "login": "lab"}}).to_string()),
            ("/v1/auth/code", Some("ABCDE-FGHJK")) => (409, r#"{"error":"device key changed"}"#.to_owned()),
            _ => (403, r#"{"error":"invalid or expired code"}"#.to_owned()),
        }
    });
    let build = config::Build { relay, auth: config::Auth::Pairing, tunnel: None, host_socket: None };
    let code = dir.join("code.txt");
    std::fs::write(&code, "ABCDE-FGHJK\n").unwrap();
    let login = crate::cloud::http::block(super::headless_sign_in_with(&build, &dir, Some("Rack 1".into()), Some(code.clone()))).unwrap();
    assert_eq!(login, "lab");
    let settings = config::load(&dir);
    assert!(settings.host_enabled && settings.account.is_some());
    assert_ne!(settings.device_id, first, "the 409 made this a new device");
    assert_eq!(secrets::read(&dir).token.as_deref(), Some(token_for(&settings.device_id).as_str()));
    // GET /v1/relay first (for its proofKey; this mock has none), then the code twice.
    let requests: Vec<_> = seen.lock().unwrap().iter().filter(|r| r.path == "/v1/auth/code").cloned().collect();
    assert_eq!(requests.len(), 2);
    let body: Value = serde_json::from_str(&requests[1].body).unwrap();
    assert_eq!((body["device"]["name"].as_str(), body["device"]["publicKey"].as_str().map(str::len)), (Some("Rack 1"), Some(44)));
    // The wrong kind of sign-in for each relay is refused before any request.
    assert!(crate::cloud::http::block(super::headless_sign_in_with(&build, &dir, None, None)).unwrap_err().contains("--pair-code-file"));
    let github = config::Build::github(build.relay.clone(), "Iv1.test".into());
    assert!(crate::cloud::http::block(super::headless_sign_in_with(&github, &dir, None, Some(code))).unwrap_err().contains("PANDACODE_RELAY_AUTH=pairing"));
    std::fs::write(dir.join("bad.txt"), "WRONG-CODE1").unwrap();
    let refused = crate::cloud::http::block(super::headless_sign_in_with(&build, &dir, None, Some(dir.join("bad.txt")))).unwrap_err();
    assert_eq!(refused, auth::BAD_CODE);
    assert_eq!(seen.lock().unwrap().iter().filter(|r| r.path == "/v1/auth/code").count(), 3, "only the bad code went out after the first sign-in");
    let _ = std::fs::remove_dir_all(dir);
}

/// Against a real `pandaos-relay` (relay/selfhost): `PANDACODE_LIVE_PANDAOS_RELAY=http://127.0.0.1:<port>`
/// and a fresh `PANDACODE_LIVE_PANDAOS_CODE` from `pandaos-relay enroll-host`, then
/// `cargo test --lib live_pandaos_relay -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "needs a running pandaos-relay and an enrollment code"]
async fn live_pandaos_relay_pairs_and_enrolls() {
    let (Ok(relay), Ok(code)) = (std::env::var("PANDACODE_LIVE_PANDAOS_RELAY"), std::env::var("PANDACODE_LIVE_PANDAOS_CODE")) else {
        return println!("skipped: set PANDACODE_LIVE_PANDAOS_RELAY and PANDACODE_LIVE_PANDAOS_CODE");
    };
    let (_, build) = parse_endpoint(json!({"kind": "url", "url": relay})).unwrap();
    println!("relay name: {:?}", auth::relay_info(&build).await.unwrap());
    let key = crypto::public_key(&crypto::generate());
    let device = |id: &str| json!({"id": id, "name": "Live test", "platform": std::env::consts::OS, "publicKey": key});
    let id = uuid::Uuid::new_v4().to_string();
    let (pairing, expires_in) = auth::pair_start(&build, device(&id), None, None).await.unwrap();
    println!("approve at {} (expires in {expires_in}s)", auth::connect_url(&tunnel::browser_end(&build).await.unwrap().0, &pairing));
    let polled = tokio::time::timeout(std::time::Duration::from_secs(5), auth::pair_poll(&build, &pairing, auth::PAIR_POLL)).await;
    assert!(polled.is_err(), "still pending without a browser approval: {:?}", polled.map(|r| r.map(|_| ())));
    let (token, account) = auth::register_code(&build, &code, device(&id), None).await.unwrap();
    assert_eq!(config::parse_token(&token).unwrap().dev, id);
    println!("enrolled as {} ({})", account.login, account.id);
    assert_eq!(auth::register_code(&build, &code, device(&id), None).await.unwrap_err(), auth::BAD_CODE, "a code works once");
    let devices = auth::relay(&build, &token, reqwest::Method::GET, "/v1/devices").await.unwrap();
    assert!(devices["devices"].as_array().unwrap().iter().any(|d| d["id"] == id.as_str()));
}

fn https_build(relay: &str) -> config::Build {
    config::Build { relay: relay.into(), auth: config::Auth::Pairing, tunnel: None, host_socket: None }
}

/// The reviewed gap: a newer start (`begin`) or a reset dropped the current attempt without telling
/// the relay, so its https approval page still offered to approve it. Both now hand back the dropped
/// https pairing to withdraw; an SSH one (its page closes with the tunnel) has none.
#[test]
fn a_newer_start_or_a_reset_withdraws_the_dropped_https_pairing() {
    let mut inner = super::super::Inner::default();
    assert!(begin(&mut inner, "a1", None).is_none(), "nothing to drop yet");
    let mut https = pending("r1");
    https.build = https_build("https://relay.example.com");
    assert!(install(&mut inner, "a1", https).is_ok());
    // Finish is polling (it took the pairing): the withdraw stays with the attempt.
    let (_pending, _cancelled) = take_pending(&mut inner, "a1").unwrap();
    let (build, pairing) = begin(&mut inner, "a2", None).expect("a newer start withdraws the old https request");
    assert_eq!((build.relay.as_str(), pairing.request_id.as_str()), ("https://relay.example.com", "r1"));
    assert!(is_current(&inner, "a2"));
    let mut https = pending("r2");
    https.build = https_build("https://relay.example.com");
    assert!(install(&mut inner, "a2", https).is_ok());
    let (_, pairing) = drop_attempt(&mut inner).expect("a reset withdraws it too");
    assert_eq!(pairing.request_id, "r2");
    assert!(inner.relay_attempt.is_none() && drop_attempt(&mut inner).is_none());
    begin(&mut inner, "a3", Some(ssh_target("box.example")));
    assert!(install(&mut inner, "a3", pending("r3")).is_ok());
    assert!(begin(&mut inner, "a4", None).is_none(), "over SSH the page closes with the attempt");
}

/// A relay like relay/selfhost/pairing.ts for one device: a newer `pair/start` replaces the pending
/// request, polls for a replaced or cancelled request get 410, the current one is approved.
/// `on_path` runs for each request first (the test's cancel landing during that call).
fn replacing_relay(on_path: impl Fn(&str) + Send + 'static) -> (config::Build, crate::cloud::http::mock::Seen) {
    use std::sync::Mutex;
    let state = Mutex::new((0usize, None::<String>));
    let id = "0123456789abcdef0123456789abcdef";
    let (relay, seen) = crate::cloud::http::mock::serve(move |request, _| {
        on_path(&request.path);
        let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
        let mut state = state.lock().unwrap();
        match request.path.as_str() {
            "/v1/relay" => (200, json!({"kind": "pandaos-relay", "name": "Lab", "id": id, "fingerprint": auth::relay_fingerprint(id)}).to_string()),
            "/v1/pair/start" => {
                state.0 += 1;
                let request_id = format!("{:0>43}", state.0);
                state.1 = Some(request_id.clone());
                (200, json!({"requestId": request_id, "expiresIn": 600}).to_string())
            }
            "/v1/pair/cancel" => {
                if state.1.as_deref() == body["requestId"].as_str() {
                    state.1 = None;
                }
                (200, r#"{"ok":true}"#.to_owned())
            }
            "/v1/auth/pair" if state.1.as_deref() == body["requestId"].as_str() => {
                (200, json!({"token": token_for("d1"), "account": {"id": "pandaos:1", "login": "lab"}}).to_string())
            }
            "/v1/auth/pair" => (410, r#"{"error":"pairing request expired"}"#.to_owned()),
            _ => (404, r#"{"error":"not found"}"#.to_owned()),
        }
    });
    (https_build(&relay), seen)
}

/// The reviewed race: Cancel, then a quick retry to the same relay, while the first start was still
/// awaiting. The stale start stops at the next check: before `pair/start` it never sends one; after
/// it, its request is withdrawn. Either way the retry's request is the relay's pending one and is approved.
#[tokio::test]
async fn a_cancelled_start_never_replaces_the_retry_request() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    for cancel_during in ["/v1/relay", "/v1/pair/start"] {
        let first_live = Arc::new(AtomicBool::new(true));
        let cancel = first_live.clone();
        // The user cancels while the first attempt's call is at the relay.
        let (build, seen) = replacing_relay(move |path| {
            if path == cancel_during {
                cancel.store(false, Ordering::SeqCst);
            }
        });
        let key = crypto::generate();
        let first = || first_live.load(Ordering::SeqCst);
        let mut relay = config::RelayOverride { name: String::new(), endpoint: config::Endpoint::Url { url: build.relay.clone() } };
        let stale = start_for_attempt(&first, &mut relay, build.clone(), &key, "d1".into()).await;
        assert_eq!(stale.err().as_deref(), Some(CANCELLED), "cancel during {cancel_during}");
        // The retry: current throughout.
        let retry = || true;
        let (pending, _, _, url) = start_for_attempt(&retry, &mut relay, build.clone(), &key, "d1".into()).await.unwrap();
        assert!(url.ends_with(&pending.pairing.request_id));
        let approved = auth::pair_poll_approved(&build, &pending.pairing, std::time::Duration::from_millis(5)).await.expect("the retry's request is still pending at the relay");
        assert_eq!(approved.token, token_for("d1"));
        let seen = seen.lock().unwrap();
        let starts = seen.iter().filter(|r| r.path == "/v1/pair/start").count();
        let cancels: Vec<Value> = seen.iter().filter(|r| r.path == "/v1/pair/cancel").map(|r| serde_json::from_str(&r.body).unwrap()).collect();
        if cancel_during == "/v1/relay" {
            assert_eq!((starts, cancels.len()), (1, 0), "the stale start never reached pair/start");
        } else {
            assert_eq!(starts, 2);
            assert_eq!(cancels.len(), 1, "the stale request was withdrawn");
            assert_ne!(cancels[0]["requestId"].as_str(), Some(pending.pairing.request_id.as_str()), "never the retry's");
        }
    }
}

/// The rollback's best-effort DELETE: over a tunnel that is no longer running it sends nothing and
/// starts no `ssh`; an https relay gets it.
#[tokio::test]
async fn the_rollback_delete_never_restarts_a_settled_tunnel() {
    let gone = ssh_target("rollback-gone.test");
    let tunnelled = config::Build { relay: "http://127.0.0.1".into(), auth: config::Auth::Pairing, tunnel: Some(gone.clone()), host_socket: None };
    let started = std::time::Instant::now();
    remove_device_if_live(&tunnelled, "t", "d1").await;
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "no ssh was started");
    assert_eq!(tunnel::live_route(&tunnelled).await, None, "and none runs now");
    let (relay, seen) = crate::cloud::http::mock::serve(|_, _| (200, r#"{"ok":true}"#.to_owned()));
    remove_device_if_live(&https_build(&relay), "t", "d1").await;
    let seen = seen.lock().unwrap();
    assert_eq!((seen[0].method.as_str(), seen[0].path.as_str(), seen[0].authorization.as_deref()), ("DELETE", "/v1/devices/d1", Some("Bearer t")));
}

/// Device ids as `config::load` keeps them (it replaces anything that is not a UUID).
const D0: &str = "0b5c0000-0000-4000-8000-0000000000d0";
const D1: &str = "0b5c0000-0000-4000-8000-0000000000d1";

/// A real `Remote` on a temp dir, as `setup` makes it: `relay` is both the saved and the process override.
fn temp_remote(token: Option<&str>, relay: Option<config::RelayOverride>) -> (super::super::Remote, PathBuf) {
    let dir = std::env::temp_dir().join(format!("pandacode-rollback-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let account = token.map(|_| config::Account { id: "github:1".into(), login: "octo".into(), avatar_url: String::new() });
    let settings = config::Settings { account, device_id: D0.into(), relay, ..config::load(&dir) };
    if let Some(token) = token {
        secrets::set_token(&dir, token).unwrap();
    }
    config::save(&dir, &settings).unwrap();
    let inner = super::super::Inner { token: token.map(str::to_owned), settings, ..Default::default() };
    let state = super::super::Remote { dir: dir.clone(), inner: std::sync::Mutex::new(inner), key: std::sync::Mutex::new(None), saving: std::sync::Mutex::new(()) };
    (state, dir)
}

/// Puts the process-wide relay override back when the test ends, even on a failed assertion.
struct OverrideBack(Option<config::RelayOverride>);
impl Drop for OverrideBack {
    fn drop(&mut self) {
        config::set_override(self.0.take());
    }
}

/// The local halves finish runs (switch, then a rollback after a cancel), on a real secrets dir:
/// the token on disk, `remote.json` and the process relay override all go back to the previous relay.
/// When the previous token cannot be written back the rollback says so and leaves this computer
/// signed out there, never the previous account with the cancelled relay's token.
#[test]
fn a_rolled_back_switch_restores_the_token_on_disk_and_the_relay_override() {
    let _back = OverrideBack(config::current_override());
    let old_relay = config::RelayOverride { name: "Old".into(), endpoint: config::Endpoint::Url { url: "https://old-relay.test".into() } };
    let new_relay = config::RelayOverride { name: "Lab".into(), endpoint: config::Endpoint::Ssh(ssh_target("rollback-new.test")) };
    let new_account = config::Account { id: "local:abc".into(), login: "lab".into(), avatar_url: String::new() };
    let signed_in = || SignedIn { token: "new-token".into(), account: new_account.clone(), device_id: D1.into() };

    let (state, dir) = temp_remote(Some("old-token"), Some(old_relay.clone()));
    config::set_override(Some(old_relay.clone()));
    let previous = switch_local(&state, Some(new_relay.clone()), Some(signed_in())).unwrap();
    assert_eq!(secrets::read(&dir).token.as_deref(), Some("new-token"), "the new token is on disk");
    assert_eq!(config::current_override().as_ref(), Some(&new_relay));
    assert_eq!(config::load(&dir).relay.as_ref(), Some(&new_relay));
    assert!(config::build().is_some_and(|build| build.tunnel.is_some()), "the override is the relay in use, with no build settings");

    rollback_local(&state, &previous).unwrap();
    assert_eq!(secrets::read(&dir).token.as_deref(), Some("old-token"), "the old token is back on disk");
    assert_eq!(config::current_override().as_ref(), Some(&old_relay), "and the old relay is the override again");
    let saved = config::load(&dir);
    assert_eq!((saved.relay.as_ref(), saved.device_id.as_str(), saved.account.map(|a| a.login)), (Some(&old_relay), D0, Some("octo".to_owned())));
    assert_eq!(state.lock().token.as_deref(), Some("old-token"));
    let _ = std::fs::remove_dir_all(&dir);

    // From PandaCode Connect (no override, signed out): the rollback removes the new token and the override.
    let (state, dir) = temp_remote(None, None);
    config::set_override(None);
    let previous = switch_local(&state, Some(new_relay.clone()), Some(signed_in())).unwrap();
    rollback_local(&state, &previous).unwrap();
    assert_eq!(secrets::read(&dir).token, None);
    assert_eq!(config::current_override(), None);
    assert_eq!(config::load(&dir).relay, None);
    let _ = std::fs::remove_dir_all(&dir);

    // The previous token cannot be written back (an unreadable secrets file refuses every write).
    let (state, dir) = temp_remote(Some("old-token"), Some(old_relay.clone()));
    config::set_override(Some(old_relay.clone()));
    let previous = switch_local(&state, Some(new_relay), Some(signed_in())).unwrap();
    std::fs::write(dir.join("connect-secrets.json"), "not json").unwrap();
    let error = rollback_local(&state, &previous).unwrap_err();
    assert!(error.starts_with(ROLLBACK_UNSAVED), "{error}");
    assert!(error.contains("corrupt"), "names the failure: {error}");
    assert_eq!(config::current_override().as_ref(), Some(&old_relay), "the previous relay is still back");
    {
        let inner = state.lock();
        assert_eq!((inner.token.as_deref(), inner.settings.account.as_ref()), (None, None), "signed out, not the old account with the new token");
    }
    let saved = config::load(&dir);
    assert_eq!((saved.relay.as_ref(), saved.account), (Some(&old_relay), None), "and saved that way");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A relay whose `POST /v1/auth/pair` lets the test's cancel land while that poll is at the relay:
/// `approve` says whether the poll then answers 200 (the approval racing the cancel) or 428.
fn racing_relay(approve: bool) -> (config::Build, crate::cloud::http::mock::Seen, tokio::sync::oneshot::Receiver<()>) {
    use std::sync::Mutex;
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let cancel = Mutex::new(Some(cancel));
    let (relay, seen) = crate::cloud::http::mock::serve(move |request, _| match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/v1/auth/pair") => {
            // The user cancels while this poll is in flight; the relay answers a moment later.
            if let Some(cancel) = cancel.lock().unwrap().take() {
                let _ = cancel.send(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            if approve {
                (200, json!({"token": token_for("d1"), "account": {"id": "pandaos:1", "login": "lab"}, "hostGrant": "control"}).to_string())
            } else {
                (428, r#"{"error":"waiting for approval"}"#.to_owned())
            }
        }
        ("DELETE", "/v1/devices/d1") => (200, r#"{"ok":true}"#.to_owned()),
        _ => (404, r#"{"error":"not found"}"#.to_owned()),
    });
    (https_build(&relay), seen, cancelled)
}

/// The reviewed race: an approval landing while Cancel is pressed. The poll already at the relay is
/// read to the end (the relay hands the token out once), and since the attempt ended, finish undoes the
/// approval: the device entry the relay just registered (with its Control grant offer) is removed again.
#[tokio::test]
async fn an_approval_racing_a_cancel_is_not_dropped_and_is_undone_at_the_relay() {
    let (build, seen, cancelled) = racing_relay(true);
    let pairing = auth::Pairing::for_test("r1");
    let polled = auth::pair_poll_approved_until(&build, &pairing, std::time::Duration::from_millis(5), async {
        let _ = cancelled.await;
    })
    .await
    .expect("the poll answered");
    let approved = polled.expect("the approval in flight is kept, not dropped with the cancel");
    assert_eq!(approved.token, token_for("d1"));
    // finish: the attempt is no longer current, so the approval is discarded at the relay.
    assert_eq!(discard_late_approval(&build, &approved.token, "d1").await.err().as_deref(), Some(CANCELLED));
    let seen = seen.lock().unwrap();
    let paths: Vec<(&str, &str)> = seen.iter().map(|r| (r.method.as_str(), r.path.as_str())).collect();
    assert_eq!(paths, [("POST", "/v1/auth/pair"), ("DELETE", "/v1/devices/d1")]);
    let bearer = format!("Bearer {}", token_for("d1"));
    assert_eq!(seen[1].authorization.as_deref(), Some(bearer.as_str()), "removed with the token the approval handed out");
}

/// A cancel that lands during a poll answered "pending" stops before the next poll; one that landed
/// before the first never sends any.
#[tokio::test]
async fn a_cancel_is_checked_between_polls() {
    let (build, seen, cancelled) = racing_relay(false);
    let pairing = auth::Pairing::for_test("r1");
    let polled = auth::pair_poll_approved_until(&build, &pairing, std::time::Duration::from_secs(30), async {
        let _ = cancelled.await;
    });
    let polled = tokio::time::timeout(std::time::Duration::from_secs(5), polled).await.expect("the pause ends with the cancel");
    assert!(matches!(polled, Ok(None)), "cancelled, nothing approved");
    assert_eq!(seen.lock().unwrap().len(), 1, "exactly the poll that was in flight");

    let (build, seen, _cancelled) = racing_relay(true);
    let polled = auth::pair_poll_approved_until(&build, &pairing, std::time::Duration::from_millis(5), std::future::ready(())).await;
    assert!(matches!(polled, Ok(None)));
    assert!(seen.lock().unwrap().is_empty(), "no poll after the cancel");
}

/// Cancel tells the UI whether it ended anything; finish keeps the tunnel while its poll is in flight.
#[test]
fn a_cancel_reports_whether_it_ended_the_attempt_and_leaves_a_running_finish_its_tunnel() {
    let status = json!({"signedIn": true, "relayConnecting": false});
    assert_eq!(cancel_reply(status.clone(), true)["cancelled"], true);
    let committed = cancel_reply(status, false);
    assert_eq!((committed["cancelled"].as_bool(), committed["signedIn"].as_bool()), (Some(false), Some(true)), "the status is still there");

    let mut inner = super::super::Inner::default();
    begin(&mut inner, "a1", Some(ssh_target("box.example")));
    assert!(install(&mut inner, "a1", pending("r1")).is_ok());
    assert!(!finish_running(&inner, "a1"), "not polling yet: the cancel settles the tunnels");
    let (_pending, _cancelled) = take_pending(&mut inner, "a1").unwrap();
    assert!(finish_running(&inner, "a1"), "polling: finish settles them after its request in flight");
    assert!(!finish_running(&inner, "a0"));
    // The switch committed (finish ended the attempt): a cancel now ends nothing.
    assert!(end(&mut inner, "a1"));
    assert!(matches!(end_cancelled(&mut inner, "a1"), (false, None)));
    assert!(!finish_running(&inner, "a1"));
}
