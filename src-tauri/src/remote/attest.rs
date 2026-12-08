//! Checking that the relay behind this host's connection is its own (docs/headless.md "PandaOS
//! relay"), before any `hostGrant` offer counts (`grants/offers.rs`).
//!
//! The server's own host reaches its relay through the relay's host socket
//! ([`config::DEFAULT_HOST_SOCKET`], `PANDACODE_RELAY_SOCKET`), never the TCP port another local
//! user could take while the relay is down. At enrollment it records the relay's `proofKey`
//! ([`config::OwnRelay`]); on every connection it sends a fresh nonce to `POST /v1/relay/attest`
//! there (relay/selfhost/host-attest.ts) and checks the answer against that key:
//!
//!   proof = base64url(HKDF-SHA256(DH(this host's key, proofKey),
//!           info = "<PROOF_CONTEXT>|<relay id>|<this device id>|host-attest:<nonce>"), 32 bytes)
//!
//! Only the holder of the relay's private key (or this host) can compute it. A missing,
//! malformed or wrong proof, another socket, or no recorded key: no offer is applied.
use super::{auth, config, crypto, tunnel};
use crate::Result;
use serde_json::json;
use x25519_dalek::StaticSecret;

pub(crate) const ATTEST_PATH: &str = "/v1/relay/attest";

/// relay/selfhost/host-attest.ts `attestBinding`.
pub(crate) fn binding(nonce: &str) -> String {
    format!("host-attest:{nonce}")
}

/// A fresh nonce: 32 random bytes, base64url without padding (43 characters).
pub(crate) fn nonce() -> String {
    use base64::Engine;
    use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Whether `proof` is the relay's answer to `nonce` for `device_id`, from the holder of `own`'s
/// recorded `proofKey`. Compared in constant time.
pub(crate) fn verify(secret: &StaticSecret, own: &config::OwnRelay, device_id: &str, nonce: &str, proof: Option<&str>) -> bool {
    let (Some(proof), Some(relay_id)) = (proof, own.relay_id()) else { return false };
    if own.proof_key.is_empty() {
        return false;
    }
    let Some(expected) = crypto::device_proof(secret, &own.proof_key, relay_id, device_id, &binding(nonce)) else { return false };
    crypto::same(&expected, proof)
}

/// Whether offers may count on a connection to `build`: this host was enrolled at this very relay
/// through its host socket ([`config::OwnRelay`]) and the connection goes through that socket.
/// Only then is an attestation worth asking for.
pub(crate) fn applies(own: Option<&config::OwnRelay>, build: &config::Build) -> bool {
    let Some(own) = own else { return false };
    cfg!(unix)
        && !own.socket.is_empty()
        && !own.proof_key.is_empty()
        && build.tunnel.is_none()
        && build.relay == own.relay
        && build.host_socket.as_deref() == Some(own.socket.as_str())
}

/// Asks the relay behind `build` (its host socket) to attest with a fresh nonce and checks the
/// answer against `own`'s recorded key. Ok means the relay there holds that key.
pub(crate) async fn attest(build: &config::Build, own: &config::OwnRelay, token: &str, secret: &StaticSecret, device_id: &str) -> Result<()> {
    if !applies(Some(own), build) {
        return Err("This connection does not go through the relay's host socket recorded at enrollment.".into());
    }
    let route = tunnel::route(build).await?;
    let nonce = nonce();
    let (status, reply, _) = auth::exchange_at(&route, Some(token), reqwest::Method::POST, ATTEST_PATH, Some(json!({"nonce": nonce}))).await?;
    if !(200..=299).contains(&status) {
        return Err(format!("The relay refused to attest (HTTP {status}): update pandaos-relay and start it with --host-socket."));
    }
    if verify(secret, own, device_id, &nonce, reply["proof"].as_str()) {
        Ok(())
    } else {
        Err("The relay at the host socket did not prove it holds the key recorded at enrollment.".into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const RELAY_ID: &str = "0123456789abcdef0123456789abcdef";

    /// The relay's side (relay/selfhost/host-attest.ts): DH is symmetric, so the relay's answer is
    /// `device_proof(relay secret, host public key, …)`.
    pub(crate) fn relay_answer(relay: &StaticSecret, host_public: &str, device_id: &str, nonce: &str) -> String {
        crypto::device_proof(relay, host_public, RELAY_ID, device_id, &binding(nonce)).unwrap()
    }

    pub(crate) fn own(relay: &StaticSecret, socket: &str) -> config::OwnRelay {
        config::OwnRelay { account: format!("local:{RELAY_ID}"), relay: "http://127.0.0.1:8790".into(), socket: socket.into(), proof_key: crypto::public_key(relay) }
    }

    #[test]
    fn only_the_recorded_key_answers() {
        let (host, relay, impostor) = (crypto::generate(), crypto::generate(), crypto::generate());
        let own = own(&relay, "/run/panda-relay/host.sock");
        let n = nonce();
        assert_eq!(n.len(), 43);
        assert_ne!(n, nonce(), "fresh every time");
        let good = relay_answer(&relay, &crypto::public_key(&host), "dev1", &n);
        assert!(verify(&host, &own, "dev1", &n, Some(&good)), "good proof accepted");
        assert!(!verify(&host, &own, "dev1", &n, None), "missing proof refused");
        assert!(!verify(&host, &own, "dev1", &n, Some("x")), "malformed proof refused");
        let forged = relay_answer(&impostor, &crypto::public_key(&host), "dev1", &n);
        assert!(!verify(&host, &own, "dev1", &n, Some(&forged)), "another relay key refused");
        assert!(!verify(&host, &own, "dev1", &nonce(), Some(&good)), "a replay for another nonce refused");
        assert!(!verify(&host, &own, "dev2", &n, Some(&good)), "bound to this device");
        let unkeyed = config::OwnRelay { proof_key: String::new(), ..own.clone() };
        assert!(!verify(&host, &unkeyed, "dev1", &n, Some(&good)), "no recorded key: nothing is trusted");
        let no_id = config::OwnRelay { account: "pandaos:1".into(), ..own };
        assert!(!verify(&host, &no_id, "dev1", &n, Some(&good)));
    }

    #[test]
    fn only_the_recorded_host_socket_applies() {
        let relay = crypto::generate();
        let own = own(&relay, "/run/panda-relay/host.sock");
        let via = |socket: Option<&str>| config::Build { host_socket: socket.map(str::to_owned), ..config::Build::pairing("http://127.0.0.1:8790".into()) };
        assert_eq!(applies(Some(&own), &via(Some("/run/panda-relay/host.sock"))), cfg!(unix));
        assert!(!applies(Some(&own), &via(None)), "plain TCP to 127.0.0.1:8790: never");
        assert!(!applies(Some(&own), &via(Some("/tmp/evil.sock"))), "another socket");
        assert!(!applies(None, &via(Some("/run/panda-relay/host.sock"))));
        let old = config::OwnRelay { socket: String::new(), proof_key: String::new(), ..own.clone() };
        assert!(!applies(Some(&old), &via(None)), "a record from before sockets: enroll again");
        let other = config::Build { relay: "http://127.0.0.1:9999".into(), ..via(Some("/run/panda-relay/host.sock")) };
        assert!(!applies(Some(&own), &other));
    }

    /// A relay mock on a fresh Unix socket: `handler(path, body)` answers each request (one per
    /// connection). Returns its private directory (remove when done) and the socket path.
    #[cfg(unix)]
    pub(crate) fn unix_relay<F>(handler: F) -> (std::path::PathBuf, String)
    where
        F: Fn(&str, &str) -> (u16, String) + Send + Sync + 'static,
    {
        let dir = std::env::temp_dir().join(format!("pc-attest-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("host.sock");
        let std_listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let handler = std::sync::Arc::new(handler);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let listener = tokio::net::UnixListener::from_std(std_listener).unwrap();
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mut data = Vec::new();
                    let mut buf = [0u8; 4096];
                    let (head, body) = loop {
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        if n == 0 { break (String::new(), String::new()) }
                        data.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&data).to_string();
                        let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if body.len() >= length { break (head.to_owned(), body.to_owned()) }
                    };
                    let path = head.split_whitespace().nth(1).unwrap_or_default().to_owned();
                    let (status, answer) = handler(&path, &body);
                    let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}", answer.len());
                    let _ = stream.write_all(reply.as_bytes()).await;
                }
            });
        });
        (dir, path.to_string_lossy().into_owned())
    }

    /// A relay at a Unix socket that attests with `key` for `host_public` / `device_id`.
    #[cfg(unix)]
    pub(crate) fn attesting_relay(key: StaticSecret, host_public: String, device_id: &'static str) -> (std::path::PathBuf, String) {
        unix_relay(move |path, body| match path {
            ATTEST_PATH => {
                let nonce = serde_json::from_str::<serde_json::Value>(body).ok().and_then(|v| v["nonce"].as_str().map(str::to_owned)).unwrap_or_default();
                (200, json!({"proof": relay_answer(&key, &host_public, device_id, &nonce)}).to_string())
            }
            _ => (404, r#"{"error":"not found"}"#.to_owned()),
        })
    }

    /// End to end over a Unix socket: an impostor relay at the socket (its own key) is refused; the
    /// relay holding the recorded key is accepted; a TCP build never gets as far as asking.
    #[cfg(unix)]
    #[tokio::test]
    async fn attestation_over_the_host_socket() {
        let host = crypto::generate();
        let relay = crypto::generate();
        let host_public = crypto::public_key(&host);
        let build_at = |socket: &str| config::Build { host_socket: Some(socket.to_owned()), ..config::Build::pairing("http://127.0.0.1:8790".into()) };

        let (good_dir, good_socket) = attesting_relay(relay.clone(), host_public.clone(), "dev1");
        let recorded = own(&relay, &good_socket);
        attest(&build_at(&good_socket), &recorded, "t", &host, "dev1").await.expect("the relay with the recorded key");

        let (bad_dir, bad_socket) = attesting_relay(crypto::generate(), host_public.clone(), "dev1");
        let at_impostor = config::OwnRelay { socket: bad_socket.clone(), ..recorded.clone() };
        let refused = attest(&build_at(&bad_socket), &at_impostor, "t", &host, "dev1").await.unwrap_err();
        assert!(refused.contains("did not prove"), "{refused}");
        assert!(attest(&build_at(&bad_socket), &recorded, "t", &host, "dev1").await.is_err(), "not the recorded socket");
        assert!(attest(&config::Build::pairing("http://127.0.0.1:8790".into()), &recorded, "t", &host, "dev1").await.is_err(), "TCP: refused before any request");
        let _ = std::fs::remove_dir_all(good_dir);
        let _ = std::fs::remove_dir_all(bad_dir);
    }
}
