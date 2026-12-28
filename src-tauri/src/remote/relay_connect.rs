//! Connect to PandaOS (docs/ipc.md, docs/pandaos.md): switches this computer from PandaCode
//! Connect to a PandaOS server's own relay, reached at an https address or through an SSH
//! tunnel, and pairs in the browser. One relay at a time: connecting signs out of the old one,
//! and `remote_relay_reset` goes back to PandaCode Connect.
use super::{auth, config, crypto, emit_presence, emit_status, orchestrate, remote, secrets, socket, tunnel};
use crate::Result;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A browser pairing waiting for approval: the relay it is for, and the device id it pairs
/// (a new one when the relay had another key for this computer's id).
pub(crate) struct Pending {
    relay: config::RelayOverride,
    build: config::Build,
    pairing: auth::Pairing,
    device_id: String,
    /// The approval page's local TCP port (SSH on Unix): open until this pairing is dropped.
    _forward: Option<tunnel::BrowserForward>,
}

/// One Connect to PandaOS attempt, from `remote_relay_connect_start` until its finish or cancel.
/// While it is the current attempt, `relayConnecting` is true and its SSH tunnel is kept. Finish
/// and cancel name the attempt, so a stale call (from an attempt the user already left) never
/// touches a newer one.
pub(crate) struct Attempt {
    id: String,
    target: Option<config::SshTarget>,
    /// Set once the relay accepted the pairing request; finish takes it while it polls.
    pending: Option<Pending>,
    /// An https pairing to withdraw at the relay on cancel ([`auth::pair_cancel`]), so its approval
    /// page, still reachable there, says it was cancelled. Over SSH the page closes with the attempt.
    withdraw: Option<Withdraw>,
}

/// An https pairing to withdraw at the relay: the build it went to and the pairing (its verifier).
type Withdraw = (config::Build, auth::Pairing);

/// How long a cancel waits for the relay to withdraw the request before giving up on it.
const WITHDRAW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Returned to a start, finish or cancel whose attempt is no longer the current one.
const CANCELLED: &str = "Connecting to PandaOS was cancelled.";

/// A cancelled switch whose rollback could not write the previous token back: this computer is
/// left signed out on the previous relay (never its account with the cancelled relay's token).
const ROLLBACK_UNSAVED: &str = "Connecting to PandaOS was stopped, but this computer's previous sign-in could not be saved back, so it is signed out. Sign in again in Settings → Remote access.";

/// One relay switch at a time: finish's switch with its rollback, and `remote_relay_reset`. Without
/// it a reset landing while a switch awaits could switch in between, and the cancelled switch's
/// rollback would then put the previous relay back over the reset.
fn switch_gate() -> &'static tokio::sync::Mutex<()> {
    static GATE: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    GATE.get_or_init(Default::default)
}

/// An attempt id from the UI: 1-64 of `A-Z a-z 0-9 _ -`.
fn valid_attempt_id(id: &str) -> Result<&str> {
    let ok = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok { Ok(id) } else { Err("Invalid attempt id.".into()) }
}

/// Makes `id` the current attempt; any other ends (its poll is cancelled). Returns the https pairing
/// of the attempt it replaced, to withdraw at the relay ([`withdraw_later`]).
fn begin(inner: &mut super::Inner, id: &str, target: Option<config::SshTarget>) -> Option<Withdraw> {
    let replaced = drop_attempt(inner);
    inner.relay_attempt = Some(Attempt { id: id.to_owned(), target, pending: None, withdraw: None });
    replaced
}

/// Ends the current attempt, whichever it is (a newer start, a reset), and its poll. Returns its
/// https pairing, if it had one, so its approval page can be told it was cancelled.
fn drop_attempt(inner: &mut super::Inner) -> Option<Withdraw> {
    let withdraw = inner.relay_attempt.as_mut().and_then(|attempt| attempt.withdraw.take());
    inner.cancel_pairing();
    withdraw
}

/// Withdraws a dropped attempt's pairing in the background (best effort, bounded): the new attempt
/// does not wait for the old relay.
fn withdraw_later(dropped: Option<Withdraw>) {
    if let Some((build, pairing)) = dropped {
        tauri::async_runtime::spawn(async move { withdraw(&build, &pairing).await });
    }
}

fn is_current(inner: &super::Inner, id: &str) -> bool {
    inner.relay_attempt.as_ref().is_some_and(|attempt| attempt.id == id)
}

/// Hands a started pairing to attempt `id`. Hands it back when that attempt was cancelled or
/// replaced while it started: the caller then withdraws it ([`orphaned`]) and drops it, closing its browser port.
fn install(inner: &mut super::Inner, id: &str, pending: Pending) -> std::result::Result<(), Box<Pending>> {
    match inner.relay_attempt.as_mut() {
        Some(attempt) if attempt.id == id && attempt.pending.is_none() => {
            attempt.withdraw = withdrawable(&pending);
            attempt.pending = Some(pending);
            Ok(())
        }
        _ => Err(Box::new(pending)),
    }
}

/// An https pairing, to withdraw at the relay when its attempt ends unapproved (its approval page stays
/// reachable there). None over SSH: the page closes with the attempt's tunnel.
fn withdrawable(pending: &Pending) -> Option<Withdraw> {
    https_pairing(&pending.build, &pending.pairing)
}

fn https_pairing(build: &config::Build, pairing: &auth::Pairing) -> Option<Withdraw> {
    build.tunnel.is_none().then(|| (build.clone(), pairing.clone()))
}

/// What to withdraw for a pairing whose attempt was cancelled before it could be installed (a cancel
/// that arrived while the relay was starting it): the cancel found nothing to withdraw then.
fn orphaned(pending: Box<Pending>) -> Option<Withdraw> {
    withdrawable(&pending)
}

/// Withdraws `pairing` at the relay (best effort, bounded by [`WITHDRAW_TIMEOUT`]), so its approval
/// page says it was cancelled. Failures are only recorded.
async fn withdraw(build: &config::Build, pairing: &auth::Pairing) {
    match tokio::time::timeout(WITHDRAW_TIMEOUT, auth::pair_cancel(build, pairing)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => super::diagnostics::record("relay.cancel", error),
        Err(_) => super::diagnostics::record("relay.cancel", "The relay did not answer the cancel in time"),
    }
}

/// Takes attempt `id`'s pairing for finish to poll; the attempt stays current until it ends.
fn take_pending(inner: &mut super::Inner, id: &str) -> Result<(Pending, tokio::sync::oneshot::Receiver<()>)> {
    let attempt = inner.relay_attempt.as_mut().filter(|attempt| attempt.id == id).ok_or(CANCELLED)?;
    let pending = attempt.pending.take().ok_or("Start connecting to PandaOS first.")?;
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    inner.pairing_cancel = Some(cancel);
    Ok((pending, cancelled))
}

/// Ends attempt `id` for a cancel: as [`end`], returning the pairing to withdraw at the relay
/// (https only). None when `id` is stale (nothing changes) or there is nothing to withdraw.
fn end_cancelled(inner: &mut super::Inner, id: &str) -> (bool, Option<Withdraw>) {
    let withdraw = inner.relay_attempt.as_mut().filter(|attempt| attempt.id == id).and_then(|attempt| attempt.withdraw.take());
    (end(inner, id), withdraw)
}

/// Whether finish is polling (or switching) for attempt `id`: it then settles the tunnels itself once
/// its request in flight has answered, so a cancel must not stop the tunnel under it.
fn finish_running(inner: &super::Inner, id: &str) -> bool {
    is_current(inner, id) && inner.pairing_cancel.is_some()
}

/// Ends attempt `id` if it is still current; a stale id changes nothing.
fn end(inner: &mut super::Inner, id: &str) -> bool {
    let current = is_current(inner, id);
    if current {
        inner.cancel_pairing();
    }
    current
}

/// The tunnels to keep: the active relay's and the current attempt's.
fn keep_tunnels(inner: &super::Inner, active: Option<config::SshTarget>) -> Vec<config::SshTarget> {
    let attempt = inner.relay_attempt.as_ref().and_then(|attempt| attempt.target.clone());
    active.into_iter().chain(attempt).collect()
}

/// The relay in use, for `remote_status`.
pub(super) fn relay_view() -> Value {
    if let Some(relay) = config::current_override() {
        return json!({"kind": "pandaos", "name": display_name(&relay), "via": relay.via(), "address": address(&relay.endpoint)});
    }
    match config::build() {
        Some(build) if build.auth == config::Auth::Pairing => {
            json!({"kind": "pandaos", "name": "PandaOS relay", "via": if build.relay.starts_with("http://") { "http" } else { "https" }, "address": build.relay})
        }
        _ => json!({"kind": "connect", "name": "PandaCode Connect", "via": "https", "address": Value::Null}),
    }
}

fn address(endpoint: &config::Endpoint) -> String {
    match endpoint {
        config::Endpoint::Url { url } => url.clone(),
        config::Endpoint::Ssh(target) if target.user.is_empty() => format!("{}:{}", target.host, target.port),
        config::Endpoint::Ssh(target) => format!("{}@{}:{}", target.user, target.host, target.port),
    }
}

fn display_name(relay: &config::RelayOverride) -> String {
    if relay.name.is_empty() {
        match &relay.endpoint {
            config::Endpoint::Url { url } => url.split_once("://").map_or(url.as_str(), |(_, host)| host).to_owned(),
            config::Endpoint::Ssh(target) => target.host.clone(),
        }
    } else {
        relay.name.clone()
    }
}

/// The endpoint from the UI: `{kind:"url", url}` (a bare host means https) or
/// `{kind:"ssh", host, user, port}`, checked into a relay this computer can use.
pub(crate) fn parse_endpoint(value: Value) -> Result<(config::RelayOverride, config::Build)> {
    let endpoint: config::Endpoint = serde_json::from_value(value).map_err(|_| "Enter the PandaOS relay's https:// address, or an SSH host, user and port.")?;
    let endpoint = match endpoint {
        config::Endpoint::Url { url } => {
            let url = url.trim();
            let url = if url.contains("://") { url.to_owned() } else { format!("https://{url}") };
            let url = config::parse_relay_url(&url).ok_or("Use the relay's https:// address with no path or credentials (plain http only for 127.0.0.1 or [::1]).")?;
            config::Endpoint::Url { url }
        }
        config::Endpoint::Ssh(target) => config::Endpoint::Ssh(config::validate_ssh(&target)?),
    };
    let relay = config::RelayOverride { name: String::new(), endpoint };
    let build = relay.build().ok_or("That relay address is not usable.")?;
    Ok((relay, build))
}

/// Ends any attempt in progress (its poll too) and any tunnel the active relay does not use. An
/// https pairing it had is withdrawn at the relay first (best effort, bounded), so its page says so.
async fn cancel_pending(app: &tauri::AppHandle) {
    let dropped = drop_attempt(&mut remote(app).lock());
    if let Some((build, pairing)) = dropped {
        withdraw(&build, &pairing).await;
    }
    settle_tunnels(app).await;
}

/// Stops every tunnel but the active relay's and the current attempt's.
async fn settle_tunnels(app: &tauri::AppHandle) {
    settle_tunnels_keeping(app, None).await;
}

/// [`settle_tunnels`], also keeping `extra` for a moment (a rollback's best-effort DELETE).
async fn settle_tunnels_keeping(app: &tauri::AppHandle, extra: Option<config::SshTarget>) {
    let active = config::current_override().and_then(|relay| relay.build()).and_then(|build| build.tunnel);
    let mut keep = keep_tunnels(&remote(app).lock(), active);
    keep.extend(extra);
    tunnel::retain(&keep).await;
}

/// Checks the relay is a PandaOS relay, asks it to pair this computer and opens the approval
/// page in the browser. The URL is built here from the relay's base URL and request id.
/// `attemptId` (optional; one is made when absent) names this attempt for finish and cancel. `openBrowser: false` (set by
/// the web server for every browser tab, web_server.rs `web_args`) skips opening it on this computer's desktop: the
/// reply's `url` (with `opened: false`) is for the tab to open.
#[tauri::command]
pub async fn remote_relay_connect_start(app: tauri::AppHandle, endpoint: Value, attempt_id: Option<String>, open_browser: Option<bool>) -> Result<Value> {
    let (mut relay, build) = parse_endpoint(endpoint)?;
    let id = match attempt_id {
        Some(id) => valid_attempt_id(&id)?.to_owned(),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let replaced = begin(&mut remote(&app).lock(), &id, build.tunnel.clone());
    withdraw_later(replaced);
    settle_tunnels(&app).await;
    emit_status(&app);
    let started = match start_pairing(&app, &id, &mut relay, build).await {
        Ok((pending, info, expires_in, url)) => {
            let (request_id, codeless, confirmation) = (pending.pairing.request_id.clone(), pending.pairing.codeless, pending.pairing.confirmation.clone());
            let refused = install(&mut remote(&app).lock(), &id, pending).err();
            match refused.map(orphaned) {
                None => Ok((request_id, codeless, confirmation, info, expires_in, url)),
                // Cancelled while the relay started it: over https withdraw it there too, so its page says so.
                Some(withdraw_now) => {
                    if let Some((build, pairing)) = withdraw_now {
                        withdraw(&build, &pairing).await;
                    }
                    Err(CANCELLED.to_string())
                }
            }
        }
        Err(error) => {
            end(&mut remote(&app).lock(), &id);
            Err(error)
        }
    };
    let (request_id, codeless, confirmation, info, expires_in, url) = match started {
        Ok(started) => started,
        Err(error) => {
            settle_tunnels(&app).await;
            emit_status(&app);
            return Err(error);
        }
    };
    let (name, via) = (display_name(&relay), relay.via());
    // The key the pairing request carried (start_pairing made sure of it): the page shows its fingerprint.
    let device_fingerprint = remote(&app).ensure_secret().map(|secret| auth::key_fingerprint_text(&crypto::fingerprint(&crypto::public_key(&secret)))).unwrap_or_default();
    let opened = open_browser.unwrap_or(true) && crate::open_external_url(url.clone()).await.is_ok();
    emit_status(&app);
    let device_name = config::device_name();
    let started = Started {
        attempt_id: &id,
        request_id: &request_id,
        url: &url,
        expires_in,
        name: &name,
        via,
        codeless,
        confirmation: confirmation.as_deref(),
        device_fingerprint: &device_fingerprint,
        device_name: &device_name,
        in_tab: !open_browser.unwrap_or(true),
    };
    Ok(start_reply(&started, &info, opened))
}

/// What the start reply describes, besides the relay's identity.
struct Started<'a> {
    attempt_id: &'a str,
    request_id: &'a str,
    url: &'a str,
    expires_in: u64,
    name: &'a str,
    via: &'a str,
    codeless: bool,
    /// A codeless request's confirmation (`ABC-DEF`), which only this dialog shows and the page asks for.
    confirmation: Option<&'a str>,
    /// This computer's key fingerprint (`AB12 CD34 …`), the "Key fingerprint" the approval page shows.
    device_fingerprint: &'a str,
    /// The device name the pairing request carried, the "Device" the approval page shows.
    device_name: &'a str,
    /// Started from a browser tab (`openBrowser: false`): the tab, not this computer's desktop, opens `url`.
    in_tab: bool,
}

/// The start reply: `attemptId` for finish and cancel; `deviceName` and `deviceFingerprint` are this
/// computer's name and key fingerprint, the values the approval page shows under "Device" and "Key
/// fingerprint" and the ones the user matches before approving; `fingerprint` is the relay ID label the page shows (it names the
/// relay, it does not authenticate it); `codeless` says whether the page approves without a code, and
/// `confirmation` (null unless codeless) is what the user types on that page instead; `openInTab` says the call came from
/// a browser tab, so the page was not opened on this computer and the tab opens `url` itself.
fn start_reply(started: &Started<'_>, info: &auth::RelayInfo, opened: bool) -> Value {
    json!({
        "attemptId": started.attempt_id, "requestId": started.request_id, "url": started.url, "expiresIn": started.expires_in,
        "name": started.name, "via": started.via, "relayId": info.id, "fingerprint": info.fingerprint, "codeless": started.codeless, "opened": opened,
        "confirmation": started.confirmation, "deviceFingerprint": started.device_fingerprint, "deviceName": started.device_name, "openInTab": started.in_tab,
    })
}

/// The finish reply: `remote_status`, plus `serverHost` (`{id, name, granted}` or null): the server's own
/// PandaCode host as the relay named it, and whether the approval granted this computer Control there.
fn finish_reply(mut status: Value, host: Option<&auth::ServerHost>) -> Value {
    let host = host.map_or(Value::Null, |host| json!({"id": host.id, "name": host.name, "granted": host.granted}));
    if let Some(object) = status.as_object_mut() {
        object.insert("serverHost".into(), host);
    }
    status
}

async fn start_pairing(app: &tauri::AppHandle, id: &str, relay: &mut config::RelayOverride, build: config::Build) -> Result<(Pending, auth::RelayInfo, u64, String)> {
    let state = remote(app);
    let current = || is_current(&state.lock(), id);
    let key = state.ensure_secret()?;
    let device_id = state.device_id();
    start_for_attempt(&current, relay, build, &key, device_id).await
}

/// Pair starts in flight, one per relay at a time ([`start_for_attempt`]).
fn pair_starts() -> &'static super::gate::Gates {
    static STARTS: std::sync::OnceLock<super::gate::Gates> = std::sync::OnceLock::new();
    STARTS.get_or_init(Default::default)
}

/// The relay a pairing goes to, as the pair-start gate names it.
fn relay_key(build: &config::Build) -> String {
    build.tunnel.as_ref().map_or_else(|| build.relay.clone(), |target| format!("{target:?}"))
}

/// Starts a pairing for an attempt that `current` says is still the current one. It is asked again
/// after every await (the relay check, the secret read, the recheck, the start itself, the browser
/// port): an attempt the user left meanwhile stops there, withdrawing an https request it already
/// made. `pair/start` runs under a per-relay gate with the check just before it, so a stale start can
/// never land after a retry's: the relay keeps one pending request per device, and a later stale one
/// would replace the retry's (whose poll would then get 410).
async fn start_for_attempt(current: &(dyn Fn() -> bool + Send + Sync), relay: &mut config::RelayOverride, build: config::Build, key: &x25519_dalek::StaticSecret, device_id: String) -> Result<(Pending, auth::RelayInfo, u64, String)> {
    let still_current = || if current() { Ok(()) } else { Err(CANCELLED.to_string()) };
    // Over SSH this starts the tunnel, through its private Unix end, before anything secret
    // (the proof of the connect secret, the pairing challenge's verifier, later the token) is sent.
    let info = auth::relay_info(&build).await?;
    still_current()?;
    relay.name = info.name.clone();
    // The connect secret makes the tunnel page codeless; read over SSH, never sent or logged: only an
    // HMAC of a relay nonce proves it (auth::connect_proof_mac, relay/selfhost/connect-proof.ts).
    let secret = match &build.tunnel {
        Some(target) => tunnel::read_secret(target).await?,
        None => None,
    };
    still_current()?;
    // Immediately before the proof of the secret goes out: the same `ssh` still holds the tunnel's local end.
    if let (Some(target), Some(_)) = (&build.tunnel, &secret) {
        tunnel::recheck(target).await?;
        still_current()?;
    }
    let public_key = crypto::public_key(key);
    // Proves this computer's key, so a relay that already lists its id lets it pair again (relay/selfhost/proof.ts).
    let prover = info.prover(key);
    let device = |id: &str| json!({"id": id, "name": config::device_name(), "platform": std::env::consts::OS, "publicKey": public_key});
    let mut device_id = device_id;
    let (pairing, expires_in) = {
        let _gate = pair_starts().enter(&relay_key(&build)).await;
        still_current()?;
        match auth::pair_start(&build, device(&device_id), secret.as_deref(), prover.as_ref()).await {
            // This id is registered there with another key: pair as a new device (saved on success).
            Err(error) if error == auth::KEY_CHANGED => {
                device_id = uuid::Uuid::new_v4().to_string();
                auth::pair_start(&build, device(&device_id), secret.as_deref(), prover.as_ref()).await?
            }
            other => other?,
        }
    };
    drop(secret);
    let started = https_pairing(&build, &pairing);
    let left = || async {
        if let Some((build, pairing)) = &started {
            withdraw(build, pairing).await;
        }
        Err(CANCELLED.to_string())
    };
    if !current() {
        return left().await;
    }
    // The browser's way in: on Unix over SSH a local port opened now, closed when the attempt ends.
    let (base, forward) = tunnel::browser_end(&build).await?;
    if !current() {
        return left().await;
    }
    let url = auth::connect_url(&base, &pairing);
    Ok((Pending { relay: relay.clone(), build, pairing, device_id, _forward: forward }, info, expires_in, url))
}

/// Waits (polling every 2 s) until the browser approves attempt `attemptId`, then switches to
/// the relay. A stale attempt id is refused; a cancel or a newer start ends the wait.
#[tauri::command]
pub async fn remote_relay_connect_finish(app: tauri::AppHandle, attempt_id: String) -> Result<Value> {
    let (pending, cancelled) = take_pending(&mut remote(&app).lock(), &attempt_id)?;
    // A cancel ends the pauses between polls, never a poll in flight: its token is not lost (see below).
    let polled = auth::pair_poll_approved_until(&pending.build, &pending.pairing, auth::PAIR_POLL, async {
        let _ = cancelled.await;
    })
    .await;
    let Pending { relay, build, device_id, _forward: forward, .. } = pending;
    let mut server_host = None;
    let switched = match polled {
        Ok(Some(auth::Approved { token, account, host })) => match config::parse_token(&token) {
            Some(claims) if claims.dev == device_id => {
                // Approved, but the user may have left this attempt meanwhile: then never switch, and
                // undo what the approval did at the relay (the device entry, with any host grant offer).
                if is_current(&remote(&app).lock(), &attempt_id) {
                    server_host = host;
                    switch_for_attempt(&app, &attempt_id, relay, &build, SignedIn { token, account, device_id }).await
                } else {
                    discard_late_approval(&build, &token, &device_id).await
                }
            }
            _ => Err("The relay returned an unexpected sign-in token.".to_string()),
        },
        Ok(None) => Err(CANCELLED.to_string()),
        Err(error) => Err(error),
    };
    // The approval page's port closes with the attempt.
    drop(forward);
    end(&mut remote(&app).lock(), &attempt_id);
    if switched.is_err() {
        settle_tunnels(&app).await;
    }
    emit_status(&app);
    switched?;
    Ok(finish_reply(remote(&app).status(), server_host.as_ref()))
}

/// Undoes an approval that came back after its attempt ended (a cancel racing the final poll): the
/// relay registered the device and handed out its one token, so the device entry (and with it any
/// Control grant offer the approval bound on the server's host) is removed again, best effort, through
/// the attempt's tunnel (finish settles it only afterwards). Always the cancelled error.
async fn discard_late_approval(build: &config::Build, token: &str, device: &str) -> Result<()> {
    remove_device_if_live(build, token, device).await;
    super::diagnostics::record("relay.cancel", "Approved just as it was cancelled: the device entry at the relay was removed again");
    Err(CANCELLED.to_string())
}

/// Cancels attempt `attemptId` if it is still the current one; a stale id changes nothing. An
/// https pairing is also withdrawn at the relay (best effort, bounded), so its approval page then
/// says it was cancelled. An approval landing meanwhile is undone by finish ([`discard_late_approval`]).
/// The reply is `remote_status` plus `cancelled`: true when this ended the attempt, false when there was
/// nothing to end (the switch already committed, or the attempt already finished): the UI then shows
/// finish's own outcome (Done) instead of "cancelled".
#[tauri::command]
pub async fn remote_relay_connect_cancel(app: tauri::AppHandle, attempt_id: String) -> Value {
    let (ended, to_withdraw, finishing) = {
        let state = remote(&app);
        let mut inner = state.lock();
        let finishing = finish_running(&inner, &attempt_id);
        let (ended, to_withdraw) = end_cancelled(&mut inner, &attempt_id);
        (ended, to_withdraw, finishing)
    };
    if let Some((build, pairing)) = to_withdraw {
        withdraw(&build, &pairing).await;
    }
    if ended {
        // A finish polling or switching settles the tunnels itself once its request in flight answered,
        // so a late approval can still be undone through the tunnel.
        if !finishing {
            settle_tunnels(&app).await;
        }
        emit_status(&app);
    }
    cancel_reply(remote(&app).status(), ended)
}

/// The cancel reply: `remote_status` with `cancelled` (whether the cancel ended the attempt).
fn cancel_reply(mut status: Value, cancelled: bool) -> Value {
    if let Some(object) = status.as_object_mut() {
        object.insert("cancelled".into(), Value::Bool(cancelled));
    }
    status
}

/// Leaves the PandaOS relay (and its device list) and goes back to PandaCode Connect, signed out.
/// The attempt in progress ends first, so a switch it is running rolls back; the reset's own switch
/// then waits for that rollback ([`switch_gate`]) and is the last word.
#[tauri::command]
pub async fn remote_relay_reset(app: tauri::AppHandle) -> Result<Value> {
    cancel_pending(&app).await;
    let _turn = switch_gate().lock().await;
    if config::current_override().is_some() || remote(&app).lock().settings.relay.is_some() {
        switch(&app, None, None).await?;
    }
    Ok(remote(&app).status())
}

#[derive(Debug, Clone, PartialEq)]
struct SignedIn {
    token: String,
    account: config::Account,
    device_id: String,
}

/// The sign-in a switch replaced: what a switch for an attempt cancelled meanwhile puts back.
#[derive(Debug, Clone, PartialEq)]
struct Previous {
    relay: Option<config::RelayOverride>,
    token: Option<String>,
    account: Option<config::Account>,
    device_id: String,
    links: std::collections::BTreeMap<String, config::Link>,
}

impl Previous {
    fn signed_in(&self) -> Option<SignedIn> {
        match (&self.token, &self.account) {
            (Some(token), Some(account)) => Some(SignedIn { token: token.clone(), account: account.clone(), device_id: self.device_id.clone() }),
            _ => None,
        }
    }
}

/// Swaps `inner` to `relay`, signed in as `signed_in` (none: signed out), returning what it replaced.
fn swap(inner: &mut super::Inner, relay: Option<config::RelayOverride>, signed_in: Option<SignedIn>) -> Previous {
    let previous = Previous {
        relay: inner.settings.relay.clone(),
        token: inner.token.clone(),
        account: inner.settings.account.clone(),
        device_id: inner.settings.device_id.clone(),
        links: inner.settings.links.clone(),
    };
    inner.clear_sign_in(None);
    inner.settings.relay = relay;
    if let Some(signed_in) = signed_in {
        inner.token = Some(signed_in.token);
        inner.settings.account = Some(signed_in.account);
        inner.settings.device_id = signed_in.device_id;
    }
    previous
}

/// Puts back what [`swap`] replaced (the old sign-in, device id and links).
fn restore(inner: &mut super::Inner, previous: &Previous) {
    swap(inner, previous.relay.clone(), previous.signed_in());
    inner.settings.device_id = previous.device_id.clone();
    inner.settings.links = previous.links.clone();
}

/// Switches for attempt `attempt_id` and only keeps the switch if that attempt is still current
/// afterwards: a cancel (or a newer start) that lands while the switch awaits ends the attempt, and
/// the re-check, which also ends it, finds it gone. Then the previous relay and sign-in come back
/// and the new relay's device entry is removed (best effort). The old relay's device entry is
/// removed only once the switch is kept, so a rolled-back switch still has its old sign-in.
async fn switch_for_attempt(app: &tauri::AppHandle, attempt_id: &str, relay: config::RelayOverride, build: &config::Build, signed_in: SignedIn) -> Result<()> {
    let turn = switch_gate().lock().await;
    // A reset (or cancel) that took its turn first ended this attempt: switch nothing, undo the approval.
    if !is_current(&remote(app).lock(), attempt_id) {
        drop(turn);
        return discard_late_approval(build, &signed_in.token, &signed_in.device_id).await;
    }
    let new_token = signed_in.token.clone();
    let new_device = signed_in.device_id.clone();
    let (previous, old_build) = switch_in(app, Some(relay), Some(signed_in)).await?;
    // The attempt token held through the switch: still current (and now ended) means kept.
    if end(&mut remote(app).lock(), attempt_id) {
        drop(turn);
        sign_out_old(old_build, &previous, config::current_override().as_ref()).await;
        return Ok(());
    }
    let new_build = config::build();
    // The new relay's tunnel stays up through the rollback only for the DELETE below, then goes.
    let restored = rollback(app, &previous, new_build.as_ref().and_then(|build| build.tunnel.clone())).await;
    drop(turn);
    if let Some(build) = new_build {
        remove_device_if_live(&build, &new_token, &new_device).await;
        settle_tunnels(app).await;
    }
    restored?;
    super::diagnostics::record("relay.cancel", "Cancelled while switching: the previous relay is back");
    Err(CANCELLED.to_string())
}

/// Removes `device` at the relay a cancelled switch left (best effort, bounded), only through a
/// tunnel still running: it never starts `ssh` again after the tunnels were settled.
async fn remove_device_if_live(build: &config::Build, token: &str, device: &str) {
    let removed = tokio::time::timeout(WITHDRAW_TIMEOUT, auth::relay_if_live(build, token, reqwest::Method::DELETE, &format!("/v1/devices/{device}"))).await;
    match removed {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => super::diagnostics::record("relay.cancel", error),
        Err(_) => super::diagnostics::record("relay.cancel", "The relay did not answer the device removal in time"),
    }
}

/// Undoes [`switch_in`] after a cancel: the old token on disk and in memory, the old relay. `keep`
/// (the new relay's tunnel) survives this settle, for the caller to use once and settle again.
/// An error ([`ROLLBACK_UNSAVED`]) when the old token could not be written back.
async fn rollback(app: &tauri::AppHandle, previous: &Previous, keep: Option<config::SshTarget>) -> Result<()> {
    let restored = rollback_local(&remote(app), previous);
    super::mirror::starts::end_signed_out(app);
    after_switch_keeping(app, keep).await;
    restored
}

/// The local half of [`rollback`]: the previous token written back, the state restored, the override
/// put back and saved. When the token cannot be written, the cancelled relay's token is removed
/// (best effort) and this computer stays signed out on the previous relay: never the previous
/// account with the cancelled relay's token on disk. That is recorded and returned, not only logged.
fn rollback_local(state: &super::Remote, previous: &Previous) -> Result<()> {
    let saved = match &previous.token {
        Some(token) => secrets::set_token(&state.dir, token),
        None => secrets::remove_token(&state.dir),
    };
    {
        let mut inner = state.lock();
        restore(&mut inner, previous);
        if saved.is_err() {
            inner.clear_sign_in(None);
        }
    }
    config::set_override(previous.relay.clone());
    state.save();
    let Err(error) = saved else { return Ok(()) };
    let removed = match secrets::remove_token(&state.dir) {
        Ok(()) => String::new(),
        Err(also) => format!("; removing the cancelled relay's token failed too: {also}"),
    };
    super::diagnostics::record("relay.cancel", format!("Rolling back a cancelled switch could not save the previous token: {error}{removed}"));
    Err(format!("{ROLLBACK_UNSAVED} ({error})"))
}

/// Makes `relay` this computer's relay (none: the build's), signed in as `signed_in` or
/// signed out. The old relay's sign-in ends: its device entry is removed (best effort) unless
/// it is the same relay, and links, mirrors and devices of the old account are dropped.
async fn switch(app: &tauri::AppHandle, relay: Option<config::RelayOverride>, signed_in: Option<SignedIn>) -> Result<()> {
    let (previous, old_build) = switch_in(app, relay, signed_in).await?;
    sign_out_old(old_build, &previous, config::current_override().as_ref()).await;
    Ok(())
}

/// The local half of a switch: the new token saved, the state swapped, the socket restarted.
/// Returns what it replaced and the old relay's build, for [`sign_out_old`] or [`rollback`].
async fn switch_in(app: &tauri::AppHandle, relay: Option<config::RelayOverride>, signed_in: Option<SignedIn>) -> Result<(Previous, Option<config::Build>)> {
    let old_build = config::build();
    let previous = switch_local(&remote(app), relay, signed_in)?;
    super::mirror::starts::end_signed_out(app);
    after_switch(app).await;
    Ok((previous, old_build))
}

/// The state half of [`switch_in`]: the new token saved first (a failed write leaves the old relay
/// untouched), then the state swapped, the override set and saved. Returns what it replaced.
fn switch_local(state: &super::Remote, relay: Option<config::RelayOverride>, signed_in: Option<SignedIn>) -> Result<Previous> {
    match &signed_in {
        Some(signed_in) => secrets::set_token(&state.dir, &signed_in.token)?,
        None => secrets::remove_token(&state.dir).unwrap_or_else(|error| eprintln!("{error}")),
    }
    let previous = swap(&mut state.lock(), relay.clone(), signed_in);
    config::set_override(relay);
    state.save();
    Ok(previous)
}

async fn after_switch(app: &tauri::AppHandle) {
    after_switch_keeping(app, None).await;
}

async fn after_switch_keeping(app: &tauri::AppHandle, keep: Option<config::SshTarget>) {
    settle_tunnels_keeping(app, keep).await;
    orchestrate::links::signed_out(app);
    socket::start(app);
    emit_status(app);
    emit_presence(app);
    orchestrate::emit_status(app);
}

/// Removes this computer's device entry at the relay it left (best effort), unless it stayed there.
async fn sign_out_old(old_build: Option<config::Build>, previous: &Previous, now: Option<&config::RelayOverride>) {
    let same_relay = previous.relay.as_ref().map(|r| &r.endpoint) == now.map(|r| &r.endpoint);
    if let (Some(build), Some(token), false) = (old_build, previous.token.as_deref(), same_relay) {
        let _ = auth::relay(&build, token, reqwest::Method::DELETE, &format!("/v1/devices/{}", previous.device_id)).await;
    }
}

// Headless (`pandacode serve --sign-in`, docs/headless.md): GitHub or a PandaOS enrollment code.

const NOT_CONFIGURED: &str = "Remote access is not configured in this build (PANDACODE_RELAY_URL with PANDACODE_GITHUB_CLIENT_ID, or PANDACODE_RELAY_AUTH=pairing for a PandaOS relay).";

/// Full headless sign-in: the GitHub device flow on stdout, a PandaOS relay enrollment code read
/// from `code_file` (then `remote::headless_register`), or a token the relay's admin socket made for
/// this computer, read from `token_file` (`host_enroll::sign_in_with_token`).
pub(crate) async fn headless_sign_in(dir: &Path, name: Option<String>, code_file: Option<PathBuf>, token_file: Option<PathBuf>) -> Result<String> {
    let build = config::build().ok_or(NOT_CONFIGURED)?;
    if let Some(path) = token_file {
        if !matches!(build.auth, config::Auth::Pairing) {
            return Err("--relay-token-file needs a PandaOS relay: set PANDACODE_RELAY_URL and PANDACODE_RELAY_AUTH=pairing.".into());
        }
        let settings = super::host_enroll::sign_in_with_token(&build, dir, &path).await?;
        if settings.own_relay.is_none() {
            println!(
                "Note: enrolled over TCP, so this host never applies the Control grants SSH approvals offer. Set PANDACODE_RELAY_SOCKET={} (pandaos-relay --host-socket) and sign in again.",
                config::DEFAULT_HOST_SOCKET
            );
        }
        let login = settings.account.as_ref().map(|account| account.login.clone()).unwrap_or_default();
        println!("Signed in as {login} — this server is now hosting for your devices.");
        return Ok(login);
    }
    headless_sign_in_with(&build, dir, name, code_file).await
}

pub(super) async fn headless_sign_in_with(build: &config::Build, dir: &Path, name: Option<String>, code_file: Option<PathBuf>) -> Result<String> {
    let settings = match (code_file, &build.auth) {
        (Some(path), config::Auth::Pairing) => {
            let code = read_code_file(&path)?;
            super::headless_register(build, &auth::Credential::Code(&code), dir, name).await?
        }
        (Some(_), config::Auth::GitHub { .. }) => {
            return Err("--pair-code-file needs a PandaOS relay: set PANDACODE_RELAY_URL and PANDACODE_RELAY_AUTH=pairing.".into())
        }
        (None, config::Auth::Pairing) => {
            return Err("This PandaOS relay signs servers in with a code or a token. On the PandaOS server itself, run `sudo panda-connect sign-in --self` (or pass --relay-token-file with what `sign-in-host` printed); elsewhere pass --pair-code-file <file> with an enrollment code.".into())
        }
        (None, config::Auth::GitHub { .. }) => {
            let (flow, view) = auth::start(build).await?;
            println!(
                "PandaCode Connect sign-in: open {} and enter the code {}.",
                view["verificationUri"].as_str().unwrap_or_default(),
                view["userCode"].as_str().unwrap_or_default()
            );
            let github_token = auth::github_token(build, flow).await?;
            super::headless_register(build, &auth::Credential::GitHub(&github_token), dir, name).await?
        }
    };
    let login = settings.account.as_ref().map(|account| account.login.clone()).unwrap_or_default();
    println!("Signed in as {login} — this server is now hosting for your devices.");
    Ok(login)
}

/// The enrollment code in `path` (`pandacode serve --sign-in --pair-code-file`).
pub(crate) fn read_code_file(path: &Path) -> Result<String> {
    let size = std::fs::metadata(path).map_err(|e| format!("Could not read the code file {}: {e}", path.display()))?.len();
    if size > 4096 {
        return Err("The code file is too large: it should hold only the enrollment code.".into());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("Could not read the code file {}: {e}", path.display()))?;
    Ok(auth::valid_code(&text)?.to_owned())
}

#[cfg(test)]
#[path = "relay_connect_tests.rs"]
mod tests;
