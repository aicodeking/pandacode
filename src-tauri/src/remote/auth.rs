//! GitHub device-flow sign-in, PandaOS relay pairing and enrollment codes, and the relay's
//! HTTP API.
use super::config::{self, Account, Auth, Build};
use super::tunnel::Route;
use crate::{cloud::http, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Returned when the relay refuses the token: the device was revoked or the token expired.
pub(crate) const SIGNED_OUT: &str = "This computer was signed out of PandaCode Connect.";
/// Sign-in refused because this device id is registered with another key (HTTP 409).
pub(crate) const KEY_CHANGED: &str = "The relay has another key for this device.";
/// Cloudflare challenged the request (`cf-mitigated`): the edge blocked it, the token is fine.
/// Also the relay summary's last error for a challenged live connection (no `/`: diagnostics
/// would scrub it as a path).
pub(crate) const BLOCKED: &str = "The relay was blocked by a Cloudflare challenge. Try another network or turn off your VPN; details are in Settings → Remote access → Diagnostics.";
const GITHUB: &str = "https://github.com";
const LIMIT: usize = 1024 * 1024;

pub(crate) struct Flow {
    device_code: String,
    interval: u64,
    expires: Instant,
}

/// Form bodies here carry only validated ASCII tokens, so no escaping is needed.
fn safe(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && value.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

async fn github_form(path: &str, body: String) -> Result<Value> {
    let request = http::client(Duration::from_secs(20))?
        .post(format!("{GITHUB}{path}"))
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body);
    http::send("GitHub", request).await
}

/// The GitHub OAuth app of a GitHub-sign-in relay.
fn client_id(build: &Build) -> Result<&str> {
    match &build.auth {
        Auth::GitHub { client_id } => Ok(client_id),
        Auth::Pairing => Err(PAIRING_RELAY.into()),
    }
}

/// GitHub sign-in asked of a relay that pairs instead.
pub(crate) const PAIRING_RELAY: &str = "This computer is connected to a PandaOS relay, which signs in by pairing. Connect to PandaOS again, or switch back to PandaCode Connect first.";

pub(crate) async fn start(build: &Build) -> Result<(Flow, Value)> {
    let reply = github_form("/login/device/code", format!("client_id={}&scope=", client_id(build)?)).await?;
    let text = |key: &str| reply[key].as_str().map(str::to_owned).ok_or_else(|| format!("GitHub did not start sign-in: {}", reply["error_description"].as_str().unwrap_or("unexpected reply")));
    let (device_code, user_code, verification_uri) = (text("device_code")?, text("user_code")?, text("verification_uri")?);
    if !safe(&device_code) || !verification_uri.starts_with("https://github.com/") {
        return Err("GitHub returned an unexpected sign-in code.".into());
    }
    let expires_in = reply["expires_in"].as_u64().unwrap_or(900).min(3600);
    let flow = Flow { device_code, interval: reply["interval"].as_u64().unwrap_or(5).clamp(1, 60), expires: Instant::now() + Duration::from_secs(expires_in) };
    Ok((flow, json!({"userCode": user_code, "verificationUri": verification_uri, "expiresIn": expires_in})))
}

/// Waits for the user to approve and returns the GitHub token (kept only in memory).
pub(crate) async fn github_token(build: &Build, mut flow: Flow) -> Result<String> {
    let client_id = client_id(build)?.to_owned();
    let github_token = loop {
        if Instant::now() >= flow.expires {
            return Err("The sign-in code expired. Start again.".into());
        }
        tokio::time::sleep(Duration::from_secs(flow.interval)).await;
        let reply = github_form(
            "/login/oauth/access_token",
            format!("client_id={client_id}&device_code={}&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code", flow.device_code),
        )
        .await?;
        if let Some(token) = reply["access_token"].as_str() {
            break token.to_owned();
        }
        match reply["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => flow.interval = (flow.interval + 5).min(60),
            Some("expired_token") => return Err("The sign-in code expired. Start again.".into()),
            Some("access_denied") => return Err("Sign-in was cancelled on GitHub.".into()),
            _ => return Err(format!("GitHub sign-in failed: {}", reply["error_description"].as_str().or(reply["error"].as_str()).unwrap_or("unexpected reply"))),
        }
    };
    Ok(github_token)
}

/// Trades the GitHub token for a relay token. A 409 comes back as [`KEY_CHANGED`].
pub(crate) async fn register(build: &Build, github_token: &str, device: Value) -> Result<(String, Account)> {
    let reply = request(build, None, reqwest::Method::POST, "/v1/auth/github", Some(json!({"githubToken": github_token, "device": device}))).await?;
    signed_in(&reply)
}

/// The `{token, account}` of a sign-in reply (also what `pandaos-relay sign-in-host` prints).
pub(crate) fn signed_in(reply: &Value) -> Result<(String, Account)> {
    let token = reply["token"].as_str().filter(|token| token.len() <= 4096).ok_or("The relay did not return a token.")?.to_owned();
    let account = serde_json::from_value::<Account>(reply["account"].clone()).map_err(|_| "The relay returned an unreadable account.")?;
    Ok((token, account))
}

/// What proves this computer at a PandaOS relay: an enrollment code (headless; on PandaOS
/// `sudo panda-connect sign-in --self` mints and uses one) or the GitHub token (PandaCode Connect).
pub(crate) enum Credential<'a> {
    GitHub(&'a str),
    Code(&'a str),
}

/// Signs `device` in with `credential`. A 409 comes back as [`KEY_CHANGED`] (or [`ALREADY_REGISTERED`]).
/// `prover` proves this device's key to a PandaOS relay that already has its id.
pub(crate) async fn enroll(build: &Build, credential: &Credential<'_>, device: Value, prover: Option<&Prover<'_>>) -> Result<(String, Account)> {
    match credential {
        Credential::GitHub(token) => register(build, token, device).await,
        Credential::Code(code) => register_code(build, code, device, prover).await,
    }
}

/// Headless enrollment at a PandaOS relay: `POST /v1/auth/code {code, device, proof?}`.
pub(crate) async fn register_code(build: &Build, code: &str, device: Value, prover: Option<&Prover<'_>>) -> Result<(String, Account)> {
    let code = valid_code(code)?;
    let mut body = json!({"code": code, "device": device});
    if let Some(proof) = prover.and_then(|prover| prover.proof(&body["device"], &format!("code:{code}"))) {
        body["proof"] = json!(proof);
    }
    let (status, reply, _) = exchange(build, None, reqwest::Method::POST, "/v1/auth/code", Some(body)).await?;
    match status {
        200..=299 => signed_in(&reply),
        403 => Err(BAD_CODE.into()),
        409 => Err(conflict(&reply)),
        _ => Err(relay_error(status, &reply)),
    }
}

/// What proves this device's X25519 key to a PandaOS relay (relay/selfhost/proof.ts), so it may sign in
/// again under an id the relay already has: the id and public key alone are public there.
pub(crate) struct Prover<'a> {
    pub secret: &'a x25519_dalek::StaticSecret,
    pub relay_id: &'a str,
    /// The relay's `proofKey` (GET /v1/relay).
    pub proof_key: &'a str,
}

impl Prover<'_> {
    /// The `proof` for `device` (its `id`) bound to `binding` (`pair:<challenge>` or `code:<code>`).
    fn proof(&self, device: &Value, binding: &str) -> Option<String> {
        super::crypto::device_proof(self.secret, self.proof_key, self.relay_id, device["id"].as_str()?, binding)
    }
}

/// The relay's exact 409 `error` prefix for an id it already has, without a valid key proof
/// (relay/selfhost/pair-routes.ts `alreadyRegisteredError`).
const ALREADY_REGISTERED_ERROR: &str = "device is already registered";
/// This computer's id is registered at the relay, and the relay did not accept its key proof (or got none).
pub(crate) const ALREADY_REGISTERED: &str = "This computer is already registered at that relay, and the relay could not confirm it holds this computer’s key.";

/// A 409 from the relay: [`ALREADY_REGISTERED`] (with the server command to revoke the id), else [`KEY_CHANGED`].
fn conflict(reply: &Value) -> String {
    let Some(error) = reply["error"].as_str().filter(|error| error.starts_with(ALREADY_REGISTERED_ERROR)) else {
        return KEY_CHANGED.into();
    };
    let id = error.rsplit(' ').next().filter(|id| id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    match id {
        Some(id) => format!("{ALREADY_REGISTERED} On the server, run `sudo panda-connect revoke {id}`, then connect again."),
        None => format!("{ALREADY_REGISTERED} On the server, revoke this computer with `sudo panda-connect revoke <id>`, then connect again."),
    }
}

pub(crate) const BAD_CODE: &str = "The relay refused the code: it is wrong, expired or already used. On the server, run `sudo panda-connect sign-in --self` instead.";
/// The pairing request ran out of time (or, at a relay that does not say which, was declined).
pub(crate) const PAIR_GONE: &str = "The pairing request expired or was declined. Start again.";
/// Someone chose Deny on the approval page (the relay's 410 says `pairing request was denied`).
pub(crate) const PAIR_DENIED: &str = "The pairing request was denied on the approval page.";
/// The page stopped the request after too many wrong codes (its "Too many wrong codes" page).
pub(crate) const PAIR_FAILED: &str = "The pairing request was stopped after too many wrong codes on the approval page.";
/// The request was withdrawn before approval (the page's "Request cancelled").
pub(crate) const PAIR_CANCELLED: &str = "The pairing request was cancelled before it was approved.";
/// The relay's exact 410 `error`s (relay/selfhost/pair-routes.ts `GONE_ERRORS`): denied on its page,
/// stopped after too many wrong codes, cancelled with the verifier.
const DENIED_ERROR: &str = "pairing request was denied";
const FAILED_ERROR: &str = "pairing request was stopped after too many wrong codes";
const CANCELLED_ERROR: &str = "pairing request was cancelled";
/// The approval went through, but the relay already holds as many devices as it allows.
/// Only the server removes another device (a device token removes only itself there), so this names the server's ways.
pub(crate) const DEVICE_LIMIT: &str = "The relay already has as many devices as it allows. Remove one you no longer use on the server (`sudo panda-connect revoke <id>`, or its desktop menu PandaCode Connect › Own relay: connect a device › Revoke device), then connect again.";
/// The relay saw a different verifier than this computer's challenge.
pub(crate) const PAIR_REFUSED: &str = "The relay refused this pairing request. Start again.";
const RELAY_KIND: &str = "pandaos-relay";
/// How often a pending pairing is polled (`POST /v1/auth/pair` answers 428 until approved).
pub(crate) const PAIR_POLL: Duration = Duration::from_secs(2);

/// An enrollment code: what `enroll-host` prints (`ABCDE-FGHJK`), at most 64 characters.
pub(crate) fn valid_code(code: &str) -> Result<&str> {
    let code = code.trim();
    if code.is_empty() || code.len() > 64 || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("The enrollment code should look like ABCDE-FGHJK (letters, digits and dashes).".into());
    }
    Ok(code)
}

/// What `GET /v1/relay` says about a PandaOS relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RelayInfo {
    pub name: String,
    /// The stable relay id: 32 lower-case hex characters (`--id-file` holds the same).
    pub id: String,
    /// A short label of `id` (computed here, checked against the relay's own `fingerprint`), as
    /// the approval page shows it under "Relay ID". The id is public: this names the relay, it
    /// authenticates nothing (TLS or the SSH host key does).
    pub fingerprint: String,
    /// The relay's X25519 `proofKey` (standard base64, 32 bytes): what this device proves its key
    /// against to sign in again under an id the relay already has. None from an older relay.
    pub proof_key: Option<String>,
}

impl RelayInfo {
    /// A [`Prover`] for this relay with `secret`, when the relay publishes a proof key.
    pub(crate) fn prover<'a>(&'a self, secret: &'a x25519_dalek::StaticSecret) -> Option<Prover<'a>> {
        self.proof_key.as_deref().map(|proof_key| Prover { secret, relay_id: &self.id, proof_key })
    }
}

/// What `GET /v1/relay` says: only a PandaOS relay is accepted.
pub(crate) async fn relay_info(build: &Build) -> Result<RelayInfo> {
    relay_info_at(&super::tunnel::route(build).await?).await
}

/// `relay_info` at a known route (the tunnel's identity check uses it before the route is live).
pub(crate) async fn relay_info_at(route: &Route) -> Result<RelayInfo> {
    let (status, reply, _) = exchange_at(route, None, reqwest::Method::GET, "/v1/relay", None).await.map_err(|error| format!("{error} Is the PandaOS relay running at that address?"))?;
    if !(200..=299).contains(&status) || reply["kind"].as_str() != Some(RELAY_KIND) {
        return Err("That address is not a PandaOS relay.".into());
    }
    let id = reply["id"].as_str().and_then(valid_relay_id).ok_or("That PandaOS relay is too old: update pandaos-relay so it reports its id.")?.to_owned();
    let fingerprint = relay_fingerprint(&id);
    if reply["fingerprint"].as_str().is_some_and(|theirs| theirs != fingerprint) {
        return Err("The relay reported a fingerprint that does not match its id.".into());
    }
    let name = display_text(reply["name"].as_str().unwrap_or_default());
    let proof_key = reply["proofKey"].as_str().filter(|key| key.len() == 44 && super::crypto::fingerprint(key).len() == 32).map(str::to_owned);
    Ok(RelayInfo { name: name.trim().to_owned(), id, fingerprint, proof_key })
}

/// A relay id: exactly 32 lower-case hex characters.
pub(crate) fn valid_relay_id(id: &str) -> Option<&str> {
    (id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(id)
}

/// SHA-256 of the ASCII id, first 16 bytes, upper-case hex in groups of 4 (relay/README.md).
pub(crate) fn relay_fingerprint(id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(id.as_bytes());
    digest[..16].chunks(2).map(|pair| format!("{:02X}{:02X}", pair[0], pair[1])).collect::<Vec<_>>().join(" ")
}

/// A name from a relay as this computer shows it: control characters (C0, C1) and bidi/format
/// controls dropped, so a name can never reorder or hide the text around it; at most 64 characters.
pub(crate) fn display_text(text: &str) -> String {
    let bidi = |c: char| matches!(c as u32, 0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069);
    text.chars().filter(|&c| !c.is_control() && !bidi(c)).take(64).collect::<String>().trim().to_owned()
}

/// A device key fingerprint (`crypto::fingerprint`, 32 lower-case hex digits) as the relay's approval
/// page shows it under "Key fingerprint": upper-case hex in groups of 4, like `relay_fingerprint`.
pub(crate) fn key_fingerprint_text(hex: &str) -> String {
    let upper = hex.to_ascii_uppercase();
    upper.as_bytes().chunks(4).map(|group| String::from_utf8_lossy(group).into_owned()).collect::<Vec<_>>().join(" ")
}

/// A browser pairing in progress: the relay's request id and the verifier only this
/// computer knows (its SHA-256 went with the request). Cloned only to withdraw it (`pair_cancel`).
#[derive(Clone)]
pub(crate) struct Pairing {
    pub request_id: String,
    /// The relay will approve this request without a code (started over the tunnel with the
    /// connect secret); otherwise the page asks for `sudo panda-connect pair`'s code.
    pub codeless: bool,
    /// A codeless request's confirmation (`ABC-DEF`): the relay returned it to this computer only,
    /// the dialog shows it, and the approval page approves only with it typed in.
    pub confirmation: Option<String>,
    verifier: String,
    expires: Instant,
    /// How long past `expires` the poll still retries an outage ([`PAIR_CLAIM_GRACE`]; tests shorten it).
    grace: Duration,
}

/// How long a PandaOS relay keeps a claimed request past its expiry so a lost 200 is replayed
/// (relay/selfhost/config.ts `PAIR_CLAIM_GRACE_MS`): the poll's deadline is the request's expiry plus
/// this, so a reply lost just before the request expired is still fetched. A request nobody claimed is
/// gone at its expiry anyway (the relay answers 410), so the grace only ever extends a retry.
pub(crate) const PAIR_CLAIM_GRACE: Duration = Duration::from_secs(120);

impl Pairing {
    /// Tests: a pairing with this request id that the relay never saw.
    #[cfg(test)]
    pub(crate) fn for_test(request_id: &str) -> Self {
        Self { request_id: request_id.into(), codeless: false, confirmation: None, verifier: verifier().0, expires: Instant::now() + Duration::from_secs(60), grace: PAIR_CLAIM_GRACE }
    }

    /// Tests: the same request polled with a fresh verifier, one that did not start it.
    #[cfg(all(test, unix))]
    pub(crate) fn with_another_verifier(&self) -> Self {
        Self { verifier: verifier().0, ..self.clone() }
    }
}

/// A fresh PKCE-style verifier (32 random bytes, base64url) and its challenge.
pub(crate) fn verifier() -> (String, String) {
    use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
    use sha2::{Digest, Sha256};
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let verifier = base64::Engine::encode(&engine, bytes);
    let challenge = base64::Engine::encode(&engine, Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// `POST /v1/pair/start`: asks the relay to pair `device`; the user approves at
/// `<relay>/connect?request=<id>`. `secret` is the relay's connect secret (read over SSH from
/// `--secret-file`): only through the tunnel, and never sent itself, a proof of it (an HMAC of a
/// relay nonce, [`connect_proof_mac`]) lets the tunnel page approve without a code.
/// `prover` adds a proof of this device's key bound to the challenge, so a relay that already has its
/// id accepts it again. A 409 comes back as [`KEY_CHANGED`] or [`ALREADY_REGISTERED`].
pub(crate) async fn pair_start(build: &Build, device: Value, secret: Option<&str>, prover: Option<&Prover<'_>>) -> Result<(Pairing, u64)> {
    pair_start_proving(build, device, secret.filter(|_| build.tunnel.is_some()), prover).await
}

/// The relay's 403 for a nonce that expired or was already used (relay/selfhost/pair-routes.ts `STALE_NONCE_ERROR`): retried once.
const STALE_NONCE_ERROR: &str = "the connect nonce expired or was already used; ask for a new one";

/// [`pair_start`] once the tunnel gate is passed: with `secret`, a fresh nonce per attempt and its proof.
async fn pair_start_proving(build: &Build, device: Value, secret: Option<&str>, prover: Option<&Prover<'_>>) -> Result<(Pairing, u64)> {
    let stale = format!("Relay: {STALE_NONCE_ERROR}");
    let mut attempts = 0;
    loop {
        attempts += 1;
        match pair_start_once(build, device.clone(), secret, prover).await {
            Err(error) if error == stale && attempts < 2 => continue,
            other => return other,
        }
    }
}

async fn pair_start_once(build: &Build, device: Value, secret: Option<&str>, prover: Option<&Prover<'_>>) -> Result<(Pairing, u64)> {
    let (verifier, challenge) = verifier();
    let mut body = json!({"device": device, "challenge": challenge});
    if let Some(secret) = secret {
        if let Some(nonce) = connect_nonce(build).await? {
            body["secretProof"] = json!({"nonce": nonce, "mac": connect_proof_mac(secret, &nonce, &challenge)});
        }
    }
    if let Some(proof) = prover.and_then(|prover| prover.proof(&body["device"], &format!("pair:{challenge}"))) {
        body["proof"] = json!(proof);
    }
    let reply = request(build, None, reqwest::Method::POST, "/v1/pair/start", Some(body)).await?;
    let request_id = reply["requestId"].as_str().filter(|id| id.len() == 43 && safe(id)).ok_or("The relay returned an unexpected pairing request.")?.to_owned();
    let expires_in = reply["expiresIn"].as_u64().unwrap_or(600).clamp(10, 3600);
    let codeless = reply["codeless"].as_bool().unwrap_or(false);
    let confirmation = reply["confirmation"].as_str().filter(|text| codeless && valid_confirmation(text)).map(str::to_owned);
    Ok((Pairing { request_id, codeless, confirmation, verifier, expires: Instant::now() + Duration::from_secs(expires_in), grace: PAIR_CLAIM_GRACE }, expires_in))
}

/// What the connect-secret proof is bound to (relay/selfhost/connect-proof.ts `CONNECT_PROOF_CONTEXT`).
pub(crate) const CONNECT_PROOF_CONTEXT: &str = "pandaos-relay connect-secret v1";

/// The connect-secret proof: base64url(HMAC-SHA256(key = secret, msg = "<context>|<nonce>|<challenge>")).
/// The secret itself never leaves this computer; something answering on the tunnel's local port in
/// the relay's place learns only a MAC bound to a nonce and challenge, useless for any other request.
pub(crate) fn connect_proof_mac(secret: &str, nonce: &str, challenge: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    mac.update(format!("{CONNECT_PROOF_CONTEXT}|{nonce}|{challenge}").as_bytes());
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, mac.finalize().into_bytes())
}

/// `POST /v1/pair/nonce`: a single-use nonce for [`connect_proof_mac`]. None from a relay without
/// the route (404, an older PandaOS): pairing then needs a code, and the secret is not used.
async fn connect_nonce(build: &Build) -> Result<Option<String>> {
    let (status, reply, challenged) = exchange(build, None, reqwest::Method::POST, "/v1/pair/nonce", Some(json!({}))).await?;
    if challenged {
        return Err(BLOCKED.into());
    }
    match status {
        200..=299 => reply["nonce"].as_str().filter(|nonce| nonce.len() <= 128 && safe(nonce) && !nonce.contains('.')).map(|nonce| Some(nonce.to_owned())).ok_or_else(|| "The relay returned an unexpected connect nonce.".into()),
        404 => Ok(None),
        _ => Err(relay_error(status, &reply)),
    }
}

/// A confirmation as the relay returns it: `ABC-DEF`, Crockford base32 (relay/selfhost/config.ts `CONFIRM_CHARS`).
fn valid_confirmation(text: &str) -> bool {
    let crockford = |b: u8| b.is_ascii_digit() || (b.is_ascii_uppercase() && !matches!(b, b'I' | b'L' | b'O' | b'U'));
    let bytes = text.as_bytes();
    bytes.len() == 7 && bytes[3] == b'-' && bytes.iter().enumerate().all(|(i, &b)| i == 3 || crockford(b))
}

/// The server's own PandaCode host as an approval names it (`POST /v1/auth/pair` on a PandaOS relay):
/// `granted` when the approval bound Control on it (root's `sudo panda-connect approve <request id> --grant
/// control`; the approval page has only Approve and Deny and grants nothing).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ServerHost {
    pub id: String,
    pub name: String,
    pub granted: bool,
}

/// What an approved pairing hands back: the sign-in, and the server's host when the relay names one.
pub(crate) struct Approved {
    pub token: String,
    pub account: Account,
    pub host: Option<ServerHost>,
}

/// `host` and `hostGrant` of an approval reply; None when absent or not a device id (a UUID).
pub(crate) fn server_host(reply: &Value) -> Option<ServerHost> {
    let id = reply["host"]["id"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()).filter(|id| !id.is_nil())?.to_string();
    let name = display_text(reply["host"]["name"].as_str().unwrap_or_default());
    Some(ServerHost { id, name, granted: reply["hostGrant"].as_str() == Some("control") })
}

/// The page where the user approves `pairing`, under the relay's base URL.
pub(crate) fn connect_url(base: &str, pairing: &Pairing) -> String {
    format!("{base}/connect?request={}", pairing.request_id)
}

/// Tests: [`pair_poll_approved_until`], never cancelled.
#[cfg(test)]
pub(crate) async fn pair_poll_approved(build: &Build, pairing: &Pairing, interval: Duration) -> Result<Approved> {
    match pair_poll_approved_until(build, pairing, interval, std::future::pending()).await? {
        Some(approved) => Ok(approved),
        None => Err(PAIR_CANCELLED.into()),
    }
}

/// Tests: [`pair_poll_approved`] without the server's host.
#[cfg(test)]
pub(crate) async fn pair_poll(build: &Build, pairing: &Pairing, interval: Duration) -> Result<(String, Account)> {
    pair_poll_approved(build, pairing, interval).await.map(|approved| (approved.token, approved.account))
}

/// The longest pause between polls while the relay cannot be reached.
const POLL_RETRY_MAX: Duration = Duration::from_secs(15);

/// Polls `POST /v1/auth/pair` every `interval` until the browser approves (200), denies it (410,
/// [`PAIR_DENIED`]) or lets it expire (410, [`PAIR_GONE`]), or the relay refuses: the verifier
/// (403, [`PAIR_REFUSED`]) or, once approved, a new device over its limit (403, [`DEVICE_LIMIT`]).
/// An approval also names the server's host when the relay does ([`server_host`]).
///
/// The wait can take minutes, so a relay briefly out of reach (a connection refused or reset, a
/// timeout, the SSH tunnel restarting, a 502-504 from a proxy in front) does not end it: the poll
/// tries again with a growing pause ([`retry_pause`]) until the request expires plus the relay's
/// claim grace ([`PAIR_CLAIM_GRACE`]), and then reports what kept it from the relay. Anything the
/// relay or `ssh` says for good still ends it at once (a request that expired unclaimed: 410).
///
/// A lost approval is retried like any other outage: a PandaOS relay answers the same verifier with
/// the same sign-in until the request expires, plus the claim grace (relay/selfhost/pairing.ts
/// `exchange`, `liveUntil`), so a 200 that never arrived (the tunnel restarting, a proxy timing out),
/// even just before the request expired, comes back on the next poll instead of 410 with the device
/// registered at the relay and unknown here.
///
/// It stops when `cancelled` resolves: `Ok(None)`. Cancelling only ends a pause between polls; a poll
/// already sent is always read to the end, so an approval racing the cancel comes back as `Some` for
/// the caller to undo, never dropped with the device registered at the relay and unknown here.
pub(crate) async fn pair_poll_approved_until(build: &Build, pairing: &Pairing, interval: Duration, cancelled: impl std::future::Future<Output = ()>) -> Result<Option<Approved>> {
    let body = json!({"requestId": pairing.request_id, "verifier": pairing.verifier});
    let (mut failures, mut last_error) = (0u32, None::<String>);
    let deadline = pairing.expires + pairing.grace;
    let mut cancelled = std::pin::pin!(cancelled);
    // A pause that the cancel ends early (then the poll returns `Ok(None)`).
    macro_rules! pause {
        ($duration:expr) => {
            tokio::select! {
                biased;
                () = &mut cancelled => return Ok(None),
                () = tokio::time::sleep($duration) => {}
            }
        };
    }
    loop {
        // Checked between polls: a cancel that landed during the last one stops before the next.
        tokio::select! {
            biased;
            () = &mut cancelled => return Ok(None),
            () = std::future::ready(()) => {}
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(last_error.unwrap_or_else(|| PAIR_GONE.into()));
        }
        let (status, reply) = match poll_once(build, &body).await {
            Ok((status, _)) if matches!(status, 502..=504) => {
                failures += 1;
                last_error = Some(format!("The relay returned HTTP {status}."));
                pause!(retry_pause(interval, failures).min(deadline - now));
                continue;
            }
            Ok(answer) => answer,
            Err(NoAnswer { error, transient: true }) => {
                if failures == 0 {
                    super::diagnostics::record("relay.poll", format!("{error} Retrying until the request expires."));
                }
                failures += 1;
                last_error = Some(error);
                pause!(retry_pause(interval, failures).min(deadline - now));
                continue;
            }
            Err(NoAnswer { error, .. }) => return Err(error),
        };
        (failures, last_error) = (0, None);
        match status {
            200..=299 => {
                let (token, account) = signed_in(&reply)?;
                return Ok(Some(Approved { token, account, host: server_host(&reply) }));
            }
            // Pending; a rate limit is waited out the same way.
            428 | 429 => pause!(if status == 429 { interval * 5 } else { interval }),
            410 if reply["error"].as_str() == Some(DENIED_ERROR) => return Err(PAIR_DENIED.into()),
            410 if reply["error"].as_str() == Some(FAILED_ERROR) => return Err(PAIR_FAILED.into()),
            410 if reply["error"].as_str() == Some(CANCELLED_ERROR) => return Err(PAIR_CANCELLED.into()),
            410 => return Err(PAIR_GONE.into()),
            403 if reply["error"].as_str().is_some_and(|error| error.starts_with("device limit")) => return Err(DEVICE_LIMIT.into()),
            403 => return Err(PAIR_REFUSED.into()),
            409 => return Err(conflict(&reply)),
            _ => return Err(relay_error(status, &reply)),
        }
    }
}

/// The pause after `failures` polls in a row that did not reach the relay: `interval`, doubling, at
/// most [`POLL_RETRY_MAX`].
fn retry_pause(interval: Duration, failures: u32) -> Duration {
    interval.saturating_mul(1 << failures.saturating_sub(1).min(8)).min(POLL_RETRY_MAX.max(interval))
}

/// One poll: through the tunnel's re-checked route ([`super::tunnel::secret_route`]: the approval
/// trades the verifier for a token), classifying a failure to reach the relay.
async fn poll_once(build: &Build, body: &Value) -> std::result::Result<(u16, Value), NoAnswer> {
    let route = super::tunnel::secret_route(build).await.map_err(|error| NoAnswer { transient: super::tunnel::transient(&error), error })?;
    send_at(&route, None, reqwest::Method::POST, PAIR_PATH, Some(body.clone())).await.map(|(status, reply, _)| (status, reply))
}

/// `POST /v1/pair/cancel`: withdraws `pairing` at the relay (the verifier proves it is ours), so its
/// approval page says it was cancelled instead of approving it. Best effort: a relay that no longer
/// has it, or an older relay without the route, changes nothing here.
pub(crate) async fn pair_cancel(build: &Build, pairing: &Pairing) -> Result<()> {
    let body = json!({"requestId": pairing.request_id, "verifier": pairing.verifier});
    let (status, reply, _) = exchange(build, None, reqwest::Method::POST, "/v1/pair/cancel", Some(body)).await?;
    match status {
        200..=299 | 404 | 410 => Ok(()),
        _ => Err(relay_error(status, &reply)),
    }
}

/// An authenticated relay call. A refused token comes back as [`SIGNED_OUT`].
pub(crate) async fn relay(build: &Build, token: &str, method: reqwest::Method, path: &str) -> Result<Value> {
    request(build, Some(token), method, path, None).await
}

/// [`relay`] only through a tunnel that is already running (never starting `ssh`; the relay itself
/// when it needs none). For best-effort calls after a cancel: a tunnel just stopped stays stopped.
pub(crate) async fn relay_if_live(build: &Build, token: &str, method: reqwest::Method, path: &str) -> Result<Value> {
    let route = super::tunnel::live_route(build).await.ok_or("The SSH tunnel to that relay is closed; nothing was sent.")?;
    if let (Some(target), None) = (&build.tunnel, &route.socket) {
        super::tunnel::recheck(target).await?;
    }
    let (status, value, challenged) = exchange_at(&route, Some(token), method, path, None).await?;
    answer(status, value, challenged, path, true)
}

async fn request(build: &Build, token: Option<&str>, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
    let signed_in = token.is_some();
    let (status, value, challenged) = exchange(build, token, method, path, body).await?;
    answer(status, value, challenged, path, signed_in)
}

/// A relay reply as [`request`] returns it: the body on success, else the fixed or relay's own error.
fn answer(status: u16, value: Value, challenged: bool, path: &str, signed_in: bool) -> Result<Value> {
    if (200..=299).contains(&status) {
        return Ok(value);
    }
    if challenged {
        super::diagnostics::record("relay.blocked", format!("Cloudflare challenged {path} (HTTP {status})"));
    }
    if status == 409 && !signed_in && !challenged {
        return Err(conflict(&value));
    }
    match refusal(status, signed_in, challenged) {
        Some(error) => Err(error.into()),
        None => Err(relay_error(status, &value)),
    }
}

/// The relay's own error message, or its status.
fn relay_error(status: u16, value: &Value) -> String {
    value["error"].as_str().map(|error| format!("Relay: {}", error.chars().take(300).collect::<String>())).unwrap_or_else(|| format!("The relay returned HTTP {status}."))
}

/// The pairing poll's path: its verifier is traded for a token once approved.
const PAIR_PATH: &str = "/v1/auth/pair";

/// Whether a call carries something secret: the token, or a pairing verifier (the poll trades it for
/// a token; a cancel proves the request is ours with it).
fn carries_secret(token: Option<&str>, path: &str) -> bool {
    token.is_some() || matches!(path, PAIR_PATH | "/v1/pair/cancel")
}

/// One relay call: (status, JSON body or null, whether Cloudflare challenged it). A relay
/// behind an SSH tunnel is called through it, (re)starting it first; a call carrying a secret
/// re-checks a TCP tunnel end first ([`super::tunnel::secret_route`], Windows).
async fn exchange(build: &Build, token: Option<&str>, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<(u16, Value, bool)> {
    let route = if carries_secret(token, path) { super::tunnel::secret_route(build).await? } else { super::tunnel::route(build).await? };
    exchange_at(&route, token, method, path, body).await
}

pub(super) async fn exchange_at(route: &Route, token: Option<&str>, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<(u16, Value, bool)> {
    send_at(route, token, method, path, body).await.map_err(|no_answer| no_answer.error)
}

/// The relay did not answer in time (a request timeout).
pub(crate) const TIMED_OUT: &str = "The relay did not answer in time.";
const UNREACHABLE: &str = "Could not reach the relay. Check your connection.";
const CUT_OFF: &str = "The relay's response was cut off.";

/// A relay call that got no usable answer. `transient` when the same call may work moments later (a
/// connection refused or reset, a timeout, a reply cut off), not when it never will (a refused
/// address, a reply too large).
struct NoAnswer {
    error: String,
    transient: bool,
}

impl NoAnswer {
    fn new(error: &str, transient: bool) -> Self {
        Self { error: error.to_owned(), transient }
    }
}

async fn send_at(route: &Route, token: Option<&str>, method: reqwest::Method, path: &str, body: Option<Value>) -> std::result::Result<(u16, Value, bool), NoAnswer> {
    let client = relay_client(route).map_err(|error| NoAnswer { error, transient: false })?;
    let mut request = client.request(method, format!("{}{path}", route.base));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.header("Content-Type", "application/json").body(body.to_string());
    }
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            NoAnswer::new(TIMED_OUT, true)
        } else {
            // A request that could not even be built (a refused scheme) never works; anything else may.
            NoAnswer::new(UNREACHABLE, !e.is_builder())
        }
    })?;
    let status = response.status().as_u16();
    let challenged = response.headers().contains_key("cf-mitigated");
    let bytes = response.bytes().await.map_err(|_| NoAnswer::new(CUT_OFF, true))?;
    if bytes.len() > LIMIT {
        return Err(NoAnswer::new("The relay sent a response that is too large.", false));
    }
    Ok((status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), challenged))
}

/// The client for one route: HTTPS, or plain HTTP only to a loopback literal
/// ([`config::plain_http_allowed`], in every build) with no proxy in between; through the
/// tunnel's private Unix socket when it has one.
fn relay_client(route: &Route) -> Result<reqwest::Client> {
    let plain = config::plain_http_allowed(&route.base);
    let mut builder = reqwest::Client::builder().https_only(!plain);
    if plain {
        builder = builder.no_proxy();
    }
    #[cfg(unix)]
    if let Some(socket) = &route.socket {
        builder = builder.unix_socket(socket.as_path());
    }
    http::client_with(builder, Duration::from_secs(20))
}

/// The fixed error for a failed status, or None to pass on the relay's own message.
/// Only the relay's 401 signs out; a Cloudflare challenge never does.
fn refusal(status: u16, signed_in: bool, challenged: bool) -> Option<&'static str> {
    match status {
        _ if challenged => Some(BLOCKED),
        401 if signed_in => Some(SIGNED_OUT),
        409 if !signed_in => Some(KEY_CHANGED),
        _ => None,
    }
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
