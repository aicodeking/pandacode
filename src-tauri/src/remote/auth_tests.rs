//! Tests for `auth.rs`.
use super::*;
use std::sync::Arc;

#[test]
fn only_the_relay_itself_signs_out() {
    assert_eq!(refusal(401, true, false), Some(SIGNED_OUT));
    assert_eq!(refusal(409, false, false), Some(KEY_CHANGED));
    assert_eq!(refusal(403, true, false), None, "the relay's own 403 keeps its message");
    // A Cloudflare challenge is the edge, not the relay: never a sign-out.
    assert_eq!(refusal(403, true, true), Some(BLOCKED));
    assert_eq!(refusal(401, true, true), Some(BLOCKED));
}

/// A loopback relay answering every request with `head` and a JSON error body.
async fn relay_answering(head: &'static str) -> Build {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let body = r#"{"error":"edge said no"}"#;
            let _ = stream.write_all(format!("{head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }
    });
    Build::github(format!("http://127.0.0.1:{port}"), "test".into())
}

#[tokio::test]
async fn a_challenged_response_never_signs_out() {
    let get = |build: Build| async move { relay(&build, "token", reqwest::Method::GET, "/v1/devices").await.unwrap_err().to_string() };
    assert_eq!(get(relay_answering("HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge").await).await, BLOCKED);
    assert_eq!(get(relay_answering("HTTP/1.1 401 Unauthorized\r\ncf-mitigated: challenge").await).await, BLOCKED);
    assert_eq!(get(relay_answering("HTTP/1.1 401 Unauthorized").await).await, SIGNED_OUT);
    assert_eq!(get(relay_answering("HTTP/1.1 403 Forbidden").await).await, "Relay: edge said no");
    let register = relay_answering("HTTP/1.1 409 Conflict\r\ncf-mitigated: challenge").await;
    let refused = request(&register, None, reqwest::Method::POST, "/v1/auth/github", Some(json!({}))).await.unwrap_err().to_string();
    assert_eq!(refused, BLOCKED, "a challenged sign-in is not a key change");
}

fn token(dev: &str) -> String {
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("{}.{}", base64::Engine::encode(&engine, format!(r#"{{"acct":"pandaos:1","dev":"{dev}","iat":1,"exp":9999999999}}"#)), base64::Engine::encode(&engine, [7u8; 32]))
}

fn pairing_build(relay: String) -> Build {
    Build { relay, auth: Auth::Pairing, tunnel: None, host_socket: None }
}

const REQUEST_ID: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJ0123456";
const RELAY_ID: &str = "0123456789abcdef0123456789abcdef";

/// A mock PandaOS relay whose `/v1/auth/pair` answers the statuses in `polls` (with the relay's
/// own `error` for a deny or the device limit), then 200. `/v1/pair/cancel` answers 200 once.
fn pandaos_relay(polls: Vec<u16>) -> (Build, crate::cloud::http::mock::Seen) {
    pandaos_relay_with(polls.into_iter().map(|status| (status, "not yet")).collect())
}

fn pandaos_relay_with(polls: Vec<(u16, &'static str)>) -> (Build, crate::cloud::http::mock::Seen) {
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let polls = std::sync::Mutex::new(std::collections::VecDeque::from(polls));
    let challenge = std::sync::Mutex::new(String::new());
    let (relay, seen) = crate::cloud::http::mock::serve(move |request, _| {
        let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
        match request.path.as_str() {
            "/v1/relay" => (200, json!({"kind": "pandaos-relay", "name": "Lab\u{7}box", "version": "1", "id": RELAY_ID, "fingerprint": relay_fingerprint(RELAY_ID)}).to_string()),
            "/v1/pair/start" if body["device"]["id"] == "taken" => (409, r#"{"error":"device key changed"}"#.to_owned()),
            "/v1/pair/start" => {
                *challenge.lock().unwrap() = body["challenge"].as_str().unwrap_or_default().to_owned();
                (200, json!({"requestId": REQUEST_ID, "expiresIn": 600}).to_string())
            }
            "/v1/auth/pair" => {
                use sha2::{Digest, Sha256};
                let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
                let verified = base64::Engine::encode(&engine, Sha256::digest(body["verifier"].as_str().unwrap_or_default().as_bytes())) == *challenge.lock().unwrap();
                match polls.lock().unwrap().pop_front() {
                    Some((status, error)) => (status, json!({"error": error}).to_string()),
                    None if !verified => (403, r#"{"error":"verifier does not match"}"#.to_owned()),
                    None => (200, json!({"token": token("d1"), "account": {"id": "pandaos:1", "login": "lab", "avatarUrl": ""}}).to_string()),
                }
            }
            "/v1/pair/cancel" if cancelled.swap(true, std::sync::atomic::Ordering::SeqCst) => (410, r#"{"error":"pairing request expired or is no longer pending"}"#.to_owned()),
            "/v1/pair/cancel" => (200, r#"{"ok":true}"#.to_owned()),
            "/v1/auth/code" if body["code"] == "ABCDE-FGHJK" => (200, json!({"token": token("d1"), "account": {"id": "pandaos:1", "login": "lab"}}).to_string()),
            "/v1/auth/code" if body["device"]["id"] == "taken" => (409, r#"{"error":"device key changed"}"#.to_owned()),
            "/v1/auth/code" => (403, r#"{"error":"invalid or expired code"}"#.to_owned()),
            _ => (404, r#"{"error":"not found"}"#.to_owned()),
        }
    });
    (pairing_build(relay), seen)
}

#[tokio::test]
async fn pairing_polls_until_approved_with_the_matching_verifier() {
    let (build, seen) = pandaos_relay(vec![428, 428]);
    let info = relay_info(&build).await.unwrap();
    assert_eq!((info.name.as_str(), info.id.as_str()), ("Labbox", RELAY_ID), "control characters are dropped");
    let (pairing, expires_in) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
    assert_eq!((pairing.request_id.as_str(), expires_in), (REQUEST_ID, 600));
    assert_eq!(connect_url("http://127.0.0.1:9", &pairing), format!("http://127.0.0.1:9/connect?request={REQUEST_ID}"));
    let (relay_token, account) = pair_poll(&build, &pairing, Duration::from_millis(5)).await.unwrap();
    assert_eq!((relay_token, account.login.as_str()), (token("d1"), "lab"));
    let seen = seen.lock().unwrap();
    let polls: Vec<_> = seen.iter().filter(|r| r.path == "/v1/auth/pair").collect();
    assert_eq!(polls.len(), 3, "two pending polls, then the approval");
    let start: Value = serde_json::from_str(&seen.iter().find(|r| r.path == "/v1/pair/start").unwrap().body).unwrap();
    assert_eq!(start["challenge"].as_str().unwrap().len(), 43);
    assert!(!start.to_string().contains(&*serde_json::from_str::<Value>(&polls[0].body).unwrap()["verifier"].as_str().unwrap().to_owned()), "the verifier never travels with the request");
    assert!(start.get("secret").is_none(), "no secret without one");
}

/// A codeless start keeps the confirmation the relay returned (and only a well-formed one); an
/// approval names the server's host, with its name cleaned and whether Control was bound to it.
#[test]
fn confirmations_and_the_server_host_are_read_strictly() {
    for (text, ok) in [("ABC-123", true), ("0Z9-XYZ", true), ("abc-123", false), ("ABCD123", false), ("AB-1234", false), ("ABI-123", false), ("ABC-12U", false), ("", false)] {
        assert_eq!(valid_confirmation(text), ok, "{text}");
    }
    let id = "0b5c0000-0000-4000-8000-000000000001";
    let bidi: String = [0x202E_u32, 0x2066, 0x85].into_iter().filter_map(char::from_u32).collect();
    let reply = json!({"host": {"id": id.to_uppercase(), "name": format!(" pandaos{bidi}-box\u{7} ")}, "hostGrant": "control"});
    assert_eq!(server_host(&reply), Some(ServerHost { id: id.into(), name: "pandaos-box".into(), granted: true }));
    assert_eq!(server_host(&json!({"host": {"id": id, "name": "box"}, "hostGrant": null})).map(|host| host.granted), Some(false));
    assert_eq!(server_host(&json!({"host": {"id": id, "name": "box"}, "hostGrant": "full"})).map(|host| host.granted), Some(false), "only Control is ever bound");
    assert_eq!(server_host(&json!({"host": {"id": "../etc", "name": "box"}})), None);
    assert_eq!(server_host(&json!({"token": "t"})), None);
}

#[tokio::test]
async fn a_codeless_start_keeps_its_confirmation_and_the_approval_names_the_host() {
    let host = "0b5c0000-0000-4000-8000-000000000001";
    let (relay, _) = crate::cloud::http::mock::serve(move |request, _| match request.path.as_str() {
        "/v1/pair/start" => (200, json!({"requestId": REQUEST_ID, "expiresIn": 600, "codeless": true, "confirmation": "K7Q-4XM"}).to_string()),
        "/v1/auth/pair" => (200, json!({"token": token("d1"), "account": {"id": "local:1", "login": "lab"}, "host": {"id": host, "name": "box"}, "hostGrant": "control"}).to_string()),
        _ => (404, r#"{"error":"not found"}"#.to_owned()),
    });
    let build = pairing_build(relay);
    let (pairing, _) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
    assert_eq!((pairing.codeless, pairing.confirmation.as_deref()), (true, Some("K7Q-4XM")));
    let approved = pair_poll_approved(&build, &pairing, Duration::from_millis(5)).await.unwrap();
    assert_eq!(approved.token, token("d1"));
    assert_eq!(approved.host, Some(ServerHost { id: host.into(), name: "box".into(), granted: true }));
    // A confirmation on a request that needs a code is ignored.
    let (relay, _) = crate::cloud::http::mock::serve(|_, _| (200, json!({"requestId": REQUEST_ID, "codeless": false, "confirmation": "K7Q-4XM"}).to_string()));
    let (pairing, _) = pair_start(&pairing_build(relay), json!({"id": "d1"}), None, None).await.unwrap();
    assert_eq!(pairing.confirmation, None);
}

/// The connect secret goes with `pair/start` only to a relay reached over SSH, never to an
/// https relay (it would mean nothing there and must not leave the tunnel).
#[tokio::test]
async fn the_connect_secret_goes_only_through_a_tunnel() {
    let (build, seen) = pandaos_relay(vec![]);
    pair_start(&build, json!({"id": "d1"}), Some("s3cret"), None).await.unwrap();
    let seen = seen.lock().unwrap();
    let start: Value = serde_json::from_str(&seen.iter().find(|r| r.path == "/v1/pair/start").unwrap().body).unwrap();
    assert!(start.get("secret").is_none() && start.get("secretProof").is_none(), "a direct relay never gets the secret or a proof of it: {start}");
    assert!(!seen.iter().any(|r| r.path == "/v1/pair/nonce"), "nor is asked for a nonce");
}

/// The vector relay/selfhost/test/connect-proof.test.ts checks too: both sides compute the same MAC.
#[test]
fn the_connect_proof_matches_the_relay() {
    let secret = format!("{}{}", "A".repeat(21), "b".repeat(22));
    assert_eq!(connect_proof_mac(&secret, &"n".repeat(54), &"c".repeat(43)), "KRO5zp6r_8h6zozCLrYcw3H5GZSDW65cipMYq6pEdAY");
    assert_ne!(connect_proof_mac(&secret, &"n".repeat(54), &"d".repeat(43)), connect_proof_mac(&secret, &"n".repeat(54), &"c".repeat(43)), "bound to the challenge");
}

const SECRET: &str = "s3cretS3cretS3cretS3cretS3cretS3cretS3cret0";

/// A relay that hands out nonces (`nonce_status` for `/v1/pair/nonce`) and answers `pair/start`
/// with the statuses in `starts` (with `error`), then 200 codeless.
fn nonce_relay(nonce_status: u16, starts: Vec<(u16, &'static str)>) -> (Build, crate::cloud::http::mock::Seen) {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let starts = std::sync::Mutex::new(std::collections::VecDeque::from(starts));
    let (relay, seen) = crate::cloud::http::mock::serve(move |request, _| match request.path.as_str() {
        "/v1/pair/nonce" if nonce_status == 200 => {
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (200, json!({"nonce": format!("{:0>54}", n), "expiresIn": 60}).to_string())
        }
        "/v1/pair/nonce" => (nonce_status, r#"{"error":"not found"}"#.to_owned()),
        "/v1/pair/start" => match starts.lock().unwrap().pop_front() {
            Some((status, error)) => (status, json!({"error": error}).to_string()),
            None => (200, json!({"requestId": REQUEST_ID, "expiresIn": 600, "codeless": true, "confirmation": "K7Q-4XM"}).to_string()),
        },
        _ => (404, r#"{"error":"not found"}"#.to_owned()),
    });
    (pairing_build(relay), seen)
}

/// Over the tunnel the secret is proven, never sent: a nonce first, then an HMAC of it and this
/// request's challenge. The secret itself appears in no request.
#[tokio::test]
async fn the_connect_secret_is_proven_by_challenge_response_never_sent() {
    let (build, seen) = nonce_relay(200, vec![]);
    let (pairing, _) = pair_start_proving(&build, json!({"id": "d1"}), Some(SECRET), None).await.unwrap();
    assert!(pairing.codeless);
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|r| !r.body.contains(SECRET)), "the secret never goes out");
    let start: Value = serde_json::from_str(&seen.iter().find(|r| r.path == "/v1/pair/start").unwrap().body).unwrap();
    assert!(start.get("secret").is_none());
    let nonce = start["secretProof"]["nonce"].as_str().unwrap();
    assert_eq!(nonce, format!("{:0>54}", 0));
    let challenge = start["challenge"].as_str().unwrap();
    assert_eq!(start["secretProof"]["mac"].as_str(), Some(connect_proof_mac(SECRET, nonce, challenge).as_str()));
}

/// A stale nonce (expired, or used by a racing attempt) is retried once with a fresh one; a
/// mismatch is not retried, and a second stale reply is reported.
#[tokio::test]
async fn a_stale_nonce_is_retried_once_with_a_fresh_one() {
    let (build, seen) = nonce_relay(200, vec![(403, STALE_NONCE_ERROR)]);
    pair_start_proving(&build, json!({"id": "d1"}), Some(SECRET), None).await.unwrap();
    let nonces: Vec<String> = seen.lock().unwrap().iter().filter(|r| r.path == "/v1/pair/start").map(|r| serde_json::from_str::<Value>(&r.body).unwrap()["secretProof"]["nonce"].as_str().unwrap().to_owned()).collect();
    assert_eq!(nonces.len(), 2);
    assert_ne!(nonces[0], nonces[1], "a fresh nonce for the retry");

    let (build, _) = nonce_relay(200, vec![(403, STALE_NONCE_ERROR), (403, STALE_NONCE_ERROR)]);
    let error = pair_start_proving(&build, json!({"id": "d1"}), Some(SECRET), None).await.err().unwrap();
    assert_eq!(error, format!("Relay: {STALE_NONCE_ERROR}"));
    let (build, seen) = nonce_relay(200, vec![(403, "the relay connect secret does not match")]);
    assert_eq!(pair_start_proving(&build, json!({"id": "d1"}), Some(SECRET), None).await.err().unwrap(), "Relay: the relay connect secret does not match");
    assert_eq!(seen.lock().unwrap().iter().filter(|r| r.path == "/v1/pair/start").count(), 1, "a mismatch is not retried");
}

/// An older relay without `/v1/pair/nonce` gets no proof (and never the secret): its page asks for a code.
/// A relay that fails the nonce call otherwise stops the start.
#[tokio::test]
async fn a_relay_without_nonces_gets_no_secret_and_needs_a_code() {
    let (build, seen) = nonce_relay(404, vec![]);
    pair_start_proving(&build, json!({"id": "d1"}), Some(SECRET), None).await.unwrap();
    let start: Value = serde_json::from_str(&seen.lock().unwrap().iter().find(|r| r.path == "/v1/pair/start").unwrap().body).unwrap();
    assert!(start.get("secretProof").is_none() && start.get("secret").is_none(), "{start}");
    let (build, _) = nonce_relay(500, vec![]);
    assert!(pair_start_proving(&build, json!({"id": "d1"}), Some(SECRET), None).await.is_err());
}

#[tokio::test]
async fn pairing_ends_on_expiry_decline_refusal_and_key_change() {
    let fast = Duration::from_millis(5);
    for (status, expected) in [(410, PAIR_GONE), (403, PAIR_REFUSED), (409, KEY_CHANGED)] {
        let (build, _) = pandaos_relay(vec![428, status]);
        let (pairing, _) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
        assert_eq!(pair_poll(&build, &pairing, fast).await.unwrap_err(), expected, "HTTP {status}");
    }
    let (build, _) = pandaos_relay(vec![]);
    assert_eq!(pair_start(&build, json!({"id": "taken"}), None, None).await.err().as_deref(), Some(KEY_CHANGED));
    // A verifier the relay did not see the challenge of is refused.
    let (pairing, _) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
    let forged = Pairing { request_id: pairing.request_id.clone(), codeless: false, confirmation: None, verifier: verifier().0, expires: pairing.expires, grace: pairing.grace };
    assert_eq!(pair_poll(&build, &forged, fast).await.unwrap_err(), PAIR_REFUSED);
    // Past the deadline (the expiry plus the claim grace): no poll at all.
    let expired = Pairing { request_id: pairing.request_id, codeless: false, confirmation: None, verifier: pairing.verifier, expires: Instant::now(), grace: Duration::ZERO };
    assert_eq!(pair_poll(&build, &expired, fast).await.unwrap_err(), PAIR_GONE);
}

/// A deliberate Deny and the device limit get their own messages; an older relay's combined
/// "expired or was denied" stays the ambiguous [`PAIR_GONE`].
#[tokio::test]
async fn a_deny_and_the_device_limit_are_told_apart() {
    let fast = Duration::from_millis(5);
    for (reply, expected) in [
        ((410, "pairing request was denied"), PAIR_DENIED),
        ((410, "pairing request expired"), PAIR_GONE),
        ((410, "pairing request expired or was denied"), PAIR_GONE),
        ((403, "device limit reached (50)"), DEVICE_LIMIT),
        ((403, "verifier does not match"), PAIR_REFUSED),
    ] {
        let (build, _) = pandaos_relay_with(vec![(428, "waiting for approval"), reply]);
        let (pairing, _) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
        assert_eq!(pair_poll(&build, &pairing, fast).await.unwrap_err(), expected, "{reply:?}");
    }
    assert!(!BAD_CODE.contains("pandaos-relay enroll-host") && BAD_CODE.contains("sudo panda-connect sign-in --self"));
}

/// Too many wrong codes and a cancel are not "expired or declined": each has its own message,
/// worded like the approval page (classifyFailure in src/pandaos-connect-relay-markup.ts keys on them).
#[tokio::test]
async fn too_many_wrong_codes_and_cancel_are_their_own_errors() {
    let fast = Duration::from_millis(5);
    for (reply, expected) in [
        ((410, "pairing request was stopped after too many wrong codes"), PAIR_FAILED),
        ((410, "pairing request was cancelled"), PAIR_CANCELLED),
    ] {
        let (build, _) = pandaos_relay_with(vec![reply]);
        let (pairing, _) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
        assert_eq!(pair_poll(&build, &pairing, fast).await.unwrap_err(), expected, "{reply:?}");
    }
    assert!(PAIR_FAILED.contains("too many wrong codes") && !PAIR_FAILED.contains("expired"));
    assert!(PAIR_CANCELLED.contains("request was cancelled") && !PAIR_CANCELLED.contains("declined"));
}

/// A relay that already has this id answers 409 `device is already registered…`: that is not a key
/// change (no new device id), and the message names the server command with the id.
#[tokio::test]
async fn an_already_registered_id_is_not_a_key_change() {
    const ID: &str = "0b5c1e2a-1111-4222-8333-444455556666";
    let error = format!("device is already registered; to connect it again, revoke it first on the server: sudo panda-connect revoke {ID}");
    let (relay, _) = crate::cloud::http::mock::serve(move |_, _| (409, json!({"error": error}).to_string()));
    let build = pairing_build(relay);
    let refused = pair_start(&build, json!({"id": ID}), None, None).await.err().unwrap();
    assert!(refused.starts_with(ALREADY_REGISTERED), "{refused}");
    assert!(refused.contains(&format!("`sudo panda-connect revoke {ID}`")), "{refused}");
    assert_ne!(refused, KEY_CHANGED);
    let code = register_code(&build, "ABCDE-FGHJK", json!({"id": ID}), None).await.unwrap_err();
    assert!(code.starts_with(ALREADY_REGISTERED), "{code}");
    assert_eq!(conflict(&json!({"error": "device key changed"})), KEY_CHANGED);
    assert!(conflict(&json!({"error": "device is already registered; revoke $(rm -rf /)"})).contains("revoke <id>"), "only a UUID is echoed");
}

/// The key proof matches relay/selfhost/proof.ts byte for byte (vector made with its `computeProof`),
/// and goes with pair/start (bound to the challenge) and auth/code (bound to the code).
#[tokio::test]
async fn key_proofs_match_the_relay_and_bind_to_the_request() {
    let device = x25519_dalek::StaticSecret::from([0x11u8; 32]);
    let relay_key = "D6poTtKIZ7l/Smot7l34zpdOdrcBjj8iocTPJnhXDyA=";
    let proof = super::super::crypto::device_proof(&device, relay_key, RELAY_ID, "0b5c1e2a-1111-4222-8333-444455556666", "pair:abc");
    assert_eq!(proof.as_deref(), Some("WE3xN3ZADHdqatGcNQm1-YvjAxjtoDR99v92t_EO0cg"));
    assert_eq!(super::super::crypto::device_proof(&device, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", RELAY_ID, "d", "b"), None, "a small-order key proves nothing");

    let (build, seen) = pandaos_relay(vec![]);
    // GET /v1/relay's proofKey is read when it is a 32-byte key, ignored otherwise.
    assert_eq!(relay_info(&build).await.unwrap().proof_key, None, "this mock relay has none");
    let info = RelayInfo { name: "Lab".into(), id: RELAY_ID.into(), fingerprint: relay_fingerprint(RELAY_ID), proof_key: Some(relay_key.into()) };
    let prover = info.prover(&device).unwrap();
    pair_start(&build, json!({"id": "d1"}), None, Some(&prover)).await.unwrap();
    register_code(&build, "ABCDE-FGHJK", json!({"id": "d1"}), Some(&prover)).await.unwrap();
    let seen = seen.lock().unwrap();
    let start: Value = serde_json::from_str(&seen.iter().find(|r| r.path == "/v1/pair/start").unwrap().body).unwrap();
    let expected = super::super::crypto::device_proof(&device, relay_key, RELAY_ID, "d1", &format!("pair:{}", start["challenge"].as_str().unwrap()));
    assert_eq!(start["proof"].as_str(), expected.as_deref());
    let code: Value = serde_json::from_str(&seen.iter().find(|r| r.path == "/v1/auth/code").unwrap().body).unwrap();
    assert_eq!(code["proof"].as_str(), super::super::crypto::device_proof(&device, relay_key, RELAY_ID, "d1", "code:ABCDE-FGHJK").as_deref());
}

/// Cancel sends the request id and the verifier (never anything else); a request the relay no
/// longer has is fine.
#[tokio::test]
async fn cancel_withdraws_the_request_with_its_verifier() {
    let (build, seen) = pandaos_relay(vec![]);
    let (pairing, _) = pair_start(&build, json!({"id": "d1"}), None, None).await.unwrap();
    pair_cancel(&build, &pairing).await.unwrap();
    pair_cancel(&build, &pairing).await.unwrap();
    let seen = seen.lock().unwrap();
    let cancel: Value = serde_json::from_str(&seen.iter().find(|r| r.path == "/v1/pair/cancel").unwrap().body).unwrap();
    assert_eq!(cancel, json!({"requestId": pairing.request_id, "verifier": pairing.verifier}));
}

#[tokio::test]
async fn only_a_pandaos_relay_is_accepted_and_codes_enroll() {
    let (other, _) = crate::cloud::http::mock::serve(|_, _| (200, r#"{"kind":"something-else"}"#));
    assert_eq!(relay_info(&pairing_build(other)).await.unwrap_err(), "That address is not a PandaOS relay.");
    let (no_id, _) = crate::cloud::http::mock::serve(|_, _| (200, r#"{"kind":"pandaos-relay","name":"x"}"#));
    assert!(relay_info(&pairing_build(no_id)).await.unwrap_err().contains("too old"));
    let (forged, _) = crate::cloud::http::mock::serve(|_, _| (200, r#"{"kind":"pandaos-relay","name":"x","id":"0123456789abcdef0123456789abcdef","fingerprint":"0000 0000"}"#));
    assert!(relay_info(&pairing_build(forged)).await.unwrap_err().contains("does not match"));
    let (build, _) = pandaos_relay(vec![]);
    let (relay_token, account) = register_code(&build, " ABCDE-FGHJK\n", json!({"id": "d1"}), None).await.unwrap();
    assert_eq!((relay_token, account.login.as_str()), (token("d1"), "lab"));
    assert_eq!(register_code(&build, "ZZZZZ-ZZZZZ", json!({"id": "d1"}), None).await.unwrap_err(), BAD_CODE);
    assert_eq!(register_code(&build, "ZZZZZ-ZZZZZ", json!({"id": "taken"}), None).await.unwrap_err(), KEY_CHANGED);
    assert!(register_code(&build, "rm -rf /", json!({}), None).await.is_err());
    // GitHub sign-in is refused before any request on a pairing relay.
    assert_eq!(start(&build).await.err().map(|e| e.to_string()).as_deref(), Some(PAIRING_RELAY));
}

#[test]
fn relay_fingerprints_match_the_relay_format() {
    // relay/selfhost/pairing.ts relayFingerprint: SHA-256("abc…"), 16 bytes, groups of 4.
    let fingerprint = relay_fingerprint(RELAY_ID);
    assert_eq!(fingerprint.len(), 39);
    assert!(fingerprint.split(' ').all(|group| group.len() == 4 && group.chars().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())));
    assert_eq!(valid_relay_id(RELAY_ID), Some(RELAY_ID));
    for bad in ["", "0123456789ABCDEF0123456789ABCDEF", "0123456789abcdef", "../../etc/passwd0123456789abcdef0"] {
        assert_eq!(valid_relay_id(bad), None, "{bad}");
    }
}

/// The scheme policy is the production one, not `cfg(test)`'s: loopback HTTP is allowed,
/// anything else over HTTP is refused before a request leaves.
#[tokio::test]
async fn relay_calls_allow_plain_http_only_to_loopback() {
    assert!(relay_client(&Route::direct("http://127.0.0.1:9")).is_ok());
    let refused = relay_client(&Route::direct("http://relay.example")).unwrap().get("http://relay.example/v1/relay").send().await.unwrap_err();
    assert!(refused.is_builder() || refused.to_string().contains("scheme"), "{refused}");
}

#[test]
fn verifiers_are_fresh_and_match_their_challenge() {
    use sha2::{Digest, Sha256};
    let (a, challenge) = verifier();
    let (b, _) = verifier();
    assert_ne!(a, b);
    assert_eq!(a.len(), 43);
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    assert_eq!(base64::Engine::encode(&engine, Sha256::digest(a.as_bytes())), challenge);
}

/// A relay for the approval wait that goes away mid-wait: its first poll answers 428, the second
/// connection is dropped without a reply (reset), then it stops listening for a moment (the tunnel
/// briefly down: connections refused), comes back on the same port answering 502 once, 428, then
/// approves. Returns the build and how many polls it answered.
async fn flaky_relay() -> (Build, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let answered = Arc::new(AtomicUsize::new(0));
    let count = answered.clone();
    let reply = |status: &str, body: &str| format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let approved = json!({"token": token("d1"), "account": {"id": "pandaos:1", "login": "lab", "avatarUrl": ""}}).to_string();
    tokio::spawn(async move {
        let mut listener = Some(listener);
        for step in 0.. {
            let Some(open) = listener.as_ref() else { break };
            let Ok((mut stream, _)) = open.accept().await else { break };
            let mut request = Vec::new();
            let mut buf = [0u8; 2048];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let text = match step {
                0 => reply("428 Precondition Required", r#"{"error":"waiting for approval"}"#),
                1 => {
                    // Reset mid-wait, then down for a moment: nothing listens on the port.
                    drop(stream);
                    drop(listener.take());
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    listener = Some(tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap());
                    continue;
                }
                2 => reply("502 Bad Gateway", "bad gateway"),
                3 => reply("428 Precondition Required", r#"{"error":"waiting for approval"}"#),
                _ => reply("200 OK", &approved),
            };
            count.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(text.as_bytes()).await;
        }
    });
    (pairing_build(format!("http://127.0.0.1:{port}")), answered)
}

/// The reviewed gap: one transport error during the approval wait (a reset, the tunnel briefly
/// down) ended the whole connect. Now the poll tries again until the request expires, and the
/// approval that follows still signs in.
#[tokio::test]
async fn the_approval_wait_survives_a_relay_briefly_out_of_reach() {
    let (build, answered) = flaky_relay().await;
    let pairing = Pairing::for_test(REQUEST_ID);
    let approved = tokio::time::timeout(Duration::from_secs(10), pair_poll_approved(&build, &pairing, Duration::from_millis(10))).await.expect("finishes").expect("approved after the outage");
    assert_eq!(approved.token, token("d1"));
    assert_eq!(answered.load(std::sync::atomic::Ordering::SeqCst), 4, "428, 502, 428, then the approval");
}

/// A relay that approves, but whose 200 never arrives: the connection is reset after the request was
/// read (the SSH tunnel restarting mid-reply), then a proxy in front times out (504), then the retry
/// gets the reply a PandaOS relay keeps for that verifier (relay/selfhost/pairing.ts `exchange`): the
/// same token. Returns the build and the poll bodies it read.
async fn lost_reply_relay() -> (Build, Arc<std::sync::Mutex<Vec<Value>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let polls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = polls.clone();
    let reply = |status: &str, body: &str| format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let approved = json!({"token": token("d1"), "account": {"id": "pandaos:1", "login": "lab", "avatarUrl": ""}, "host": {"id": "0b5c0000-0000-4000-8000-0000000000aa", "name": "box"}, "hostGrant": "control"}).to_string();
    tokio::spawn(async move {
        for step in 0.. {
            let Ok((mut stream, _)) = listener.accept().await else { break };
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
                let text = String::from_utf8_lossy(&request);
                let Some(end) = text.find("\r\n\r\n") else { continue };
                let length = text[..end].lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                if request.len() >= end + 4 + length {
                    seen.lock().unwrap().push(serde_json::from_slice::<Value>(&request[end + 4..end + 4 + length]).unwrap_or(Value::Null));
                    break;
                }
            }
            let text = match step {
                0 => reply("428 Precondition Required", r#"{"error":"waiting for approval"}"#),
                // Approved and exchanged at the relay; the reply is lost: the connection just ends.
                1 => {
                    drop(stream);
                    continue;
                }
                2 => reply("504 Gateway Timeout", "gateway timeout"),
                _ => reply("200 OK", &approved),
            };
            let _ = stream.write_all(text.as_bytes()).await;
        }
    });
    (pairing_build(format!("http://127.0.0.1:{port}")), polls)
}

/// The reviewed gap: the relay deleted an approved request on its first exchange, so when that 200
/// was lost the retry got 410 and PandaCode said the request expired while the device stayed
/// registered (with a Control grant offered). The poll retries a lost reply, and the retry, with
/// the same verifier, signs in with the token and the server's host and grant.
#[tokio::test]
async fn a_lost_approval_reply_is_retried_with_the_same_verifier() {
    let (build, polls) = lost_reply_relay().await;
    let pairing = Pairing::for_test(REQUEST_ID);
    let approved = tokio::time::timeout(Duration::from_secs(10), pair_poll_approved(&build, &pairing, Duration::from_millis(10))).await.expect("finishes").expect("signed in after the lost reply");
    assert_eq!(approved.token, token("d1"));
    let host = approved.host.expect("the server's host");
    assert!(host.granted, "the Control grant the approval bound is not lost with the reply");
    let polls = polls.lock().unwrap();
    assert_eq!(polls.len(), 4, "428, the lost reply, 504, then the same sign-in");
    let expected = json!({"requestId": REQUEST_ID, "verifier": pairing.verifier});
    assert!(polls.iter().all(|poll| *poll == expected), "every retry carries the same request id and verifier: {polls:?}");
}

/// A relay that stays out of reach ends the wait only at the request's deadline, with what kept it
/// away; terminal answers (a 4xx other than 428/429, a deny) still end it at once.
#[tokio::test]
async fn an_outage_lasts_until_the_deadline_and_refusals_stay_final() {
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let mut pairing = Pairing::for_test(REQUEST_ID);
    pairing.expires = Instant::now() + Duration::from_millis(300);
    pairing.grace = Duration::from_millis(200);
    let started = Instant::now();
    let error = pair_poll_approved(&pairing_build(format!("http://127.0.0.1:{port}")), &pairing, Duration::from_millis(10)).await.err().unwrap();
    assert_eq!(error, UNREACHABLE, "the reason, not a misleading 'expired'");
    assert!(started.elapsed() >= Duration::from_millis(450), "retried until the deadline: the expiry plus the relay's claim grace");
    assert!(started.elapsed() < Duration::from_secs(5), "and no longer");
    for (reply, expected) in [((400, "bad request"), "Relay: bad request"), ((404, "unknown request"), "Relay: unknown request"), ((410, "pairing request was denied"), PAIR_DENIED)] {
        let (build, seen) = pandaos_relay_with(vec![reply]);
        let error = pair_poll(&build, &Pairing::for_test(REQUEST_ID), Duration::from_millis(5)).await.unwrap_err();
        assert_eq!(error, expected, "{reply:?}");
        assert_eq!(seen.lock().unwrap().iter().filter(|r| r.path == "/v1/auth/pair").count(), 1, "{reply:?} is not retried");
    }
    assert_eq!(retry_pause(Duration::from_secs(2), 1), Duration::from_secs(2));
    assert_eq!(retry_pause(Duration::from_secs(2), 3), Duration::from_secs(8));
    assert_eq!(retry_pause(Duration::from_secs(2), 30), POLL_RETRY_MAX);
}

#[test]
fn the_token_and_pairing_verifiers_count_as_secret() {
    assert!(carries_secret(Some("t"), "/v1/devices"));
    assert!(carries_secret(None, PAIR_PATH) && carries_secret(None, "/v1/pair/cancel"));
    assert!(!carries_secret(None, "/v1/relay") && !carries_secret(None, "/v1/pair/start"));
}

/// A relay that claims the request and loses the 200 (the connection just ends), then answers the
/// next poll, after a pause the request's expiry falls in, with the reply it kept for the verifier.
async fn late_lost_reply_relay(pause: Duration) -> Build {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let approved = json!({"token": token("d1"), "account": {"id": "pandaos:1", "login": "lab", "avatarUrl": ""}}).to_string();
    tokio::spawn(async move {
        for step in 0.. {
            let Ok((mut stream, _)) = listener.accept().await else { break };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            if step == 0 {
                // Claimed at the relay; the reply is lost while the request runs out here.
                tokio::time::sleep(pause).await;
                drop(stream);
                continue;
            }
            let text = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{approved}", approved.len());
            let _ = stream.write_all(text.as_bytes()).await;
        }
    });
    pairing_build(format!("http://127.0.0.1:{port}"))
}

/// The reviewed gap: a 200 lost just before the request expired. The relay keeps a claimed request
/// for its claim grace past the expiry (relay/selfhost/pairing.ts `liveUntil`), and the poll's
/// deadline matches it ([`PAIR_CLAIM_GRACE`]), so the retry after the expiry still signs in.
#[tokio::test]
async fn a_reply_lost_just_before_expiry_is_fetched_within_the_claim_grace() {
    assert_eq!(PAIR_CLAIM_GRACE, Duration::from_secs(120), "relay/selfhost/config.ts PAIR_CLAIM_GRACE_MS");
    let build = late_lost_reply_relay(Duration::from_millis(150)).await;
    let mut pairing = Pairing::for_test(REQUEST_ID);
    pairing.expires = Instant::now() + Duration::from_millis(50);
    pairing.grace = Duration::from_secs(5);
    let approved = tokio::time::timeout(Duration::from_secs(10), pair_poll_approved(&build, &pairing, Duration::from_millis(10))).await.expect("finishes").expect("signed in past the expiry");
    assert_eq!(approved.token, token("d1"));
    assert!(Instant::now() > pairing.expires, "the retry came after the request's own expiry");

    // Without the grace the same loss ends the wait at the expiry, with the device signed in at the relay.
    let build = late_lost_reply_relay(Duration::from_millis(150)).await;
    let mut pairing = Pairing::for_test(REQUEST_ID);
    pairing.expires = Instant::now() + Duration::from_millis(50);
    pairing.grace = Duration::ZERO;
    assert!(pair_poll_approved(&build, &pairing, Duration::from_millis(10)).await.is_err());
}
