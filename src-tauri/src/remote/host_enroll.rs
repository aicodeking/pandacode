//! Enrolling a headless host at a PandaOS relay without any code (docs/headless.md "PandaOS relay"):
//! the server's own setup asks the relay's root-only admin socket to sign the host in
//! (`pandaos-relay sign-in-host <device-json>`, no rate limit) and hands PandaCode the result.
//!
//! 1. `pandacode serve --device-json [--device-name <name>]` prints this computer as `sign-in-host`
//!    takes it, `{"id","name","platform","publicKey"}`, creating and saving its key and id on first use.
//! 2. `pandaos-relay sign-in-host '<that JSON>' > token.json` prints `{"token","account"}`.
//! 3. `pandacode serve --sign-in --relay-token-file token.json` checks the token is for this computer
//!    and that the relay lists it under this computer's key, saves it and serves.
//!
//! With `PANDACODE_RELAY_SOCKET` (PandaOS: `/run/panda-relay/host.sock`, `pandaos-relay --host-socket`)
//! every call goes through that socket, and the host records the relay as its own
//! ([`config::OwnRelay`]: account, URL, socket and the relay's `proofKey`, checked against the token
//! file's `relay.proofKey` and attested, `attest.rs`). Only then do its grant offers ever count.
//! Enrolled over TCP, the host works but never applies an offer.
use super::{attest, auth, config, crypto, secrets};
use crate::Result;
use serde_json::{json, Value};
use std::path::Path;

/// The most a token file may hold: one `{token, account}` reply is well under this.
const TOKEN_FILE_MAX: u64 = 16 * 1024;

/// This computer as the admin socket's `sign-in-host` takes it. The key and device id are saved, so a
/// later `--relay-token-file` sign-in matches them.
pub(crate) fn device_json(dir: &Path, name: Option<String>) -> Result<Value> {
    let settings = config::load(dir);
    let secret = config::load_or_create_key(secrets::read(dir).key, |text| secrets::set_key(dir, text))?;
    config::save(dir, &settings)?;
    let name = name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).unwrap_or_else(config::device_name);
    Ok(json!({"id": settings.device_id, "name": name, "platform": std::env::consts::OS, "publicKey": crypto::public_key(&secret)}))
}

/// What `sign-in-host` printed: the token, the account, and the relay's `proofKey` when the relay
/// names itself (`relay: {id, proofKey}`, newer relays).
pub(crate) struct TokenFile {
    pub token: String,
    pub account: config::Account,
    pub proof_key: Option<String>,
}

/// Never prints the token.
impl std::fmt::Debug for TokenFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenFile").field("token", &"<redacted>").field("account", &self.account.id).field("proof_key", &self.proof_key).finish()
    }
}

/// The `{token, account, relay}` in `path`: what `pandaos-relay sign-in-host` prints (its `--json`
/// reply, with `"ok": true`, works too).
pub(crate) fn read_token_file(path: &Path) -> Result<TokenFile> {
    let unreadable = |e: std::io::Error| format!("Could not read the token file {}: {e}", path.display());
    if std::fs::metadata(path).map_err(unreadable)?.len() > TOKEN_FILE_MAX {
        return Err("The token file is too large: it should hold only the JSON that `sign-in-host` printed.".into());
    }
    let text = std::fs::read_to_string(path).map_err(unreadable)?;
    let reply: Value = serde_json::from_str(text.trim()).map_err(|_| "The token file is not the JSON that `sign-in-host` printed ({\"token\",\"account\"}).")?;
    if reply["ok"] == json!(false) {
        return Err(format!("The token file holds a refusal from the relay: {}", reply["error"].as_str().unwrap_or("no reason given")));
    }
    let (token, account) = auth::signed_in(&reply)?;
    let proof_key = match &reply["relay"]["proofKey"] {
        Value::Null => None,
        Value::String(key) if key.len() == 44 && crypto::fingerprint(key).len() == 32 => Some(key.clone()),
        _ => return Err("The token file names the relay with an unreadable proofKey.".into()),
    };
    Ok(TokenFile { token, account, proof_key })
}

/// The relay this host may record as its own: only when every call goes through its host socket
/// (`build.host_socket`). Its `proofKey` must be the one the token file names (when it names one),
/// its id the one the account names, and it must answer a fresh attestation with that key.
async fn own_relay(build: &config::Build, file: &TokenFile, key: &x25519_dalek::StaticSecret, device_id: &str) -> Result<Option<config::OwnRelay>> {
    let Some(socket) = build.host_socket.clone().filter(|_| cfg!(unix)) else { return Ok(None) };
    let info = auth::relay_info(build).await?;
    let proof_key = info.proof_key.ok_or("The relay at the host socket publishes no proofKey: update pandaos-relay.")?;
    if file.proof_key.as_deref().is_some_and(|named| named != proof_key) {
        return Err("The relay at the host socket is not the one that signed this token in (its proofKey differs).".into());
    }
    if file.account.id != format!("local:{}", info.id) {
        return Err("The token's account is not the relay at the host socket.".into());
    }
    let own = config::OwnRelay { account: file.account.id.clone(), relay: build.relay.clone(), socket, proof_key };
    attest::attest(build, &own, &file.token, key, device_id).await?;
    Ok(Some(own))
}

/// `--sign-in --relay-token-file`: signs this computer in with a token the relay's admin socket made
/// for it, then enables hosting. Refuses a token for another device id, and one the relay does not
/// accept or lists under another key (this computer could not decrypt anything sent to that one).
pub(crate) async fn sign_in_with_token(build: &config::Build, dir: &Path, path: &Path) -> Result<config::Settings> {
    let file = read_token_file(path)?;
    let token = file.token.clone();
    let mut settings = config::load(dir);
    let key = secrets::read(dir).key.and_then(|text| crypto::decode_secret(&text)).ok_or("This computer has no relay key yet. Run `pandacode serve --device-json` first and sign that JSON in.")?;
    let claims = config::parse_token(&token).ok_or("The token file holds no relay token.")?;
    if claims.dev != settings.device_id {
        return Err(format!(
            "The token is for device {}, but this computer is {}. Sign in the JSON that `pandacode serve --device-json` prints on this computer.",
            claims.dev, settings.device_id
        ));
    }
    let reply = auth::relay(build, &token, reqwest::Method::GET, "/v1/devices").await?;
    let listed = reply["devices"].as_array().and_then(|devices| devices.iter().find(|device| device["id"].as_str() == Some(settings.device_id.as_str())));
    match listed {
        Some(device) if device["publicKey"].as_str() == Some(crypto::public_key(&key).as_str()) => {}
        Some(_) => return Err(auth::KEY_CHANGED.into()),
        None => return Err("The relay does not list this computer. Sign in the JSON that `pandacode serve --device-json` prints, then try again.".into()),
    }
    // The admin socket is root-only on the server: reached through its host socket and proven by its
    // key, this relay is the server's own, so its grant offers count. Over TCP they never do.
    let own = own_relay(build, &file, &key, &settings.device_id).await?;
    secrets::set_token(dir, &token)?;
    settings.host_enabled = true;
    settings.own_relay = own;
    settings.account = Some(file.account);
    config::save(dir, &settings)?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pandacode-host-enroll-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn token(dev: &str) -> String {
        use base64::Engine;
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!("{}.{}", engine.encode(format!(r#"{{"acct":"local:1","dev":"{dev}","iat":1,"exp":9999999999}}"#)), engine.encode([7u8; 32]))
    }

    /// A relay whose `GET /v1/devices` lists `listed` (id, publicKey), or answers 401 for "revoked".
    fn relay_listing(listed: Option<(String, String)>) -> config::Build {
        let (relay, _) = crate::cloud::http::mock::serve(move |request, _| match (request.path.as_str(), &listed) {
            ("/v1/devices", Some((id, key))) => (200, json!({"devices": [{"id": id, "name": "Host", "platform": "linux", "publicKey": key}]}).to_string()),
            ("/v1/devices", None) => (401, r#"{"error":"device is not registered"}"#.to_owned()),
            _ => (404, r#"{"error":"not found"}"#.to_owned()),
        });
        config::Build { relay, auth: config::Auth::Pairing, tunnel: None, host_socket: None }
    }

    #[test]
    fn device_json_is_stable_and_matches_the_saved_key() {
        let dir = temp_dir();
        let first = device_json(&dir, Some(" Rack 1 ".into())).unwrap();
        let again = device_json(&dir, None).unwrap();
        assert_eq!(first["id"], again["id"], "the id is saved on first use");
        assert_eq!(first["publicKey"], again["publicKey"], "so is the key");
        assert_eq!(first["name"], "Rack 1");
        assert_eq!(first["platform"], std::env::consts::OS);
        assert_eq!(first["id"].as_str(), Some(config::load(&dir).device_id.as_str()));
        assert_eq!(first["publicKey"].as_str().map(str::len), Some(44));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_token_file_signs_in_only_the_device_it_was_made_for() {
        let dir = temp_dir();
        let device = device_json(&dir, None).unwrap();
        let (id, key) = (device["id"].as_str().unwrap().to_owned(), device["publicKey"].as_str().unwrap().to_owned());
        let file = dir.join("token.json");
        let write = |token: String| std::fs::write(&file, json!({"token": token, "account": {"id": "local:1", "login": "box", "avatarUrl": ""}}).to_string()).unwrap();
        let sign_in = |build: config::Build| crate::cloud::http::block(async { sign_in_with_token(&build, &dir, &file).await });

        write(token("0b5c0000-0000-4000-8000-000000000000"));
        assert!(sign_in(relay_listing(Some((id.clone(), key.clone())))).unwrap_err().contains("is for device"), "another device's token");
        write(token(&id));
        assert_eq!(sign_in(relay_listing(Some((id.clone(), "x".repeat(43) + "=")))).unwrap_err(), auth::KEY_CHANGED, "listed under another key");
        assert_eq!(sign_in(relay_listing(None)).unwrap_err(), auth::SIGNED_OUT, "a token the relay refuses");
        assert!(secrets::read(&dir).token.is_none(), "nothing saved after a refusal");

        assert_eq!(config::load(&dir).own_relay, None, "a refused token trusts nothing");
        let build = relay_listing(Some((id.clone(), key)));
        let settings = sign_in(build.clone()).unwrap();
        assert!(settings.host_enabled);
        assert_eq!(settings.own_relay, None, "enrolled over TCP: hosting works, grant offers never count");
        assert!(!crate::remote::grants::offers_trusted(&config::load(&dir), Some(&build), None));
        assert_eq!(settings.account.as_ref().map(|a| a.login.as_str()), Some("box"));
        assert_eq!(secrets::read(&dir).token.as_deref(), Some(token(&id).as_str()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Through the relay's host socket (`PANDACODE_RELAY_SOCKET`): the relay's proofKey is recorded only
    /// when it matches the token file's and the relay attests with it; an impostor key refuses the sign-in.
    #[cfg(unix)]
    #[test]
    fn a_host_socket_enrollment_records_the_attested_relay_key() {
        use crate::remote::attest::tests::{relay_answer, unix_relay, RELAY_ID};
        let dir = temp_dir();
        let device = device_json(&dir, None).unwrap();
        let (id, host_key) = (device["id"].as_str().unwrap().to_owned(), device["publicKey"].as_str().unwrap().to_owned());
        let relay_key = crypto::generate();
        let relay_public = crypto::public_key(&relay_key);
        // `answering` is the key the relay at the socket really holds; it publishes `published`.
        let relay_at = |answering: x25519_dalek::StaticSecret, published: String| {
            let (id, host_key) = (id.clone(), host_key.clone());
            unix_relay(move |path, body| match path {
                "/v1/devices" => (200, json!({"devices": [{"id": id, "name": "Host", "platform": "linux", "publicKey": host_key}]}).to_string()),
                "/v1/relay" => (200, json!({"kind": "pandaos-relay", "name": "box", "id": RELAY_ID, "proofKey": published}).to_string()),
                attest::ATTEST_PATH => {
                    let nonce = serde_json::from_str::<Value>(body).ok().and_then(|v| v["nonce"].as_str().map(str::to_owned)).unwrap_or_default();
                    (200, json!({"proof": relay_answer(&answering, &host_key, &id, &nonce)}).to_string())
                }
                _ => (404, r#"{"error":"not found"}"#.to_owned()),
            })
        };
        let file = dir.join("token.json");
        std::fs::write(&file, json!({"token": token(&id), "account": {"id": format!("local:{RELAY_ID}"), "login": "box", "avatarUrl": ""}, "relay": {"id": RELAY_ID, "proofKey": relay_public}}).to_string()).unwrap();
        let build_at = |socket: &str| config::Build { host_socket: Some(socket.to_owned()), ..config::Build::pairing("http://127.0.0.1:8790".into()) };
        let sign_in = |build: config::Build| crate::cloud::http::block(async { sign_in_with_token(&build, &dir, &file).await });

        // An impostor at the socket with its own key: its proofKey is not the one sign-in-host named.
        let impostor = crypto::generate();
        let (bad_dir, bad_socket) = relay_at(impostor.clone(), crypto::public_key(&impostor));
        assert!(sign_in(build_at(&bad_socket)).unwrap_err().contains("proofKey differs"));
        // One that repeats the real (public) proofKey but cannot answer for it.
        let (copy_dir, copy_socket) = relay_at(impostor, relay_public.clone());
        assert!(sign_in(build_at(&copy_socket)).unwrap_err().contains("did not prove"));
        assert!(secrets::read(&dir).token.is_none() && config::load(&dir).own_relay.is_none(), "nothing saved after a refusal");

        let (good_dir, good_socket) = relay_at(relay_key, relay_public.clone());
        let settings = sign_in(build_at(&good_socket)).unwrap();
        let own = settings.own_relay.clone().expect("the host socket's relay, attested");
        assert_eq!((own.socket.as_str(), own.proof_key.as_str(), own.relay.as_str()), (good_socket.as_str(), relay_public.as_str(), "http://127.0.0.1:8790"));
        assert_eq!(config::load(&dir).own_relay, Some(own), "saved");
        for d in [bad_dir, copy_dir, good_dir, dir.clone()] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn token_files_are_checked_before_any_request() {
        let dir = temp_dir();
        let file = dir.join("token.json");
        for (text, expected) in [
            ("not json", "is not the JSON"),
            (r#"{"ok":false,"status":409,"error":"device key changed"}"#, "refusal from the relay: device key changed"),
            (r#"{"token":"t"}"#, "unreadable account"),
        ] {
            std::fs::write(&file, text).unwrap();
            let error = read_token_file(&file).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
        std::fs::write(&file, "x".repeat(TOKEN_FILE_MAX as usize + 1)).unwrap();
        assert!(read_token_file(&file).unwrap_err().contains("too large"));
        assert!(read_token_file(&dir.join("missing")).unwrap_err().contains("Could not read the token file"));
        // `--json` output (with "ok": true) is accepted as well.
        std::fs::write(&file, json!({"ok": true, "token": "a.b", "account": {"id": "local:1", "login": "box", "avatarUrl": ""}}).to_string()).unwrap();
        assert_eq!(read_token_file(&file).unwrap().token, "a.b");
        let key = crypto::public_key(&crypto::generate());
        std::fs::write(&file, json!({"token": "a.b", "account": {"id": "local:1", "login": "box"}, "relay": {"id": "1", "proofKey": key}}).to_string()).unwrap();
        assert_eq!(read_token_file(&file).unwrap().proof_key.as_deref(), Some(key.as_str()), "newer relays name their proofKey");
        std::fs::write(&file, json!({"token": "a.b", "account": {"id": "local:1", "login": "box"}, "relay": {"proofKey": 5}}).to_string()).unwrap();
        assert!(read_token_file(&file).unwrap_err().contains("proofKey"));
        std::fs::write(&file, json!({"token": "a.b", "account": {"id": "local:1", "login": "box"}}).to_string()).unwrap();
        // With no key on this computer there is nothing the token could belong to.
        let build = relay_listing(None);
        let error = crate::cloud::http::block(async { sign_in_with_token(&build, &dir, &file).await }).unwrap_err();
        assert!(error.contains("--device-json"), "{error}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
