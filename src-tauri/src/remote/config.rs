//! Build configuration, the persisted device settings and relay token claims.
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Refresh once fewer than 7 days are left of the token's 30.
pub(crate) fn needs_refresh(token: &str, now: i64) -> bool {
    parse_token(token).is_some_and(|claims| claims.exp - now < 7 * 24 * 3600)
}
const FILE: &str = "remote.json";

/// How a relay signs devices in: the GitHub device flow (PandaCode Connect) or browser
/// pairing and enrollment codes (a PandaOS relay, docs/pandaos.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Auth {
    GitHub { client_id: String },
    Pairing,
}

/// The relay this computer talks to. `relay` is the base URL (https, or http on loopback);
/// for a relay reached over SSH it is a display address and every call goes through the
/// tunnel instead (`tunnel::route`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Build {
    pub relay: String,
    pub auth: Auth,
    pub tunnel: Option<SshTarget>,
    /// The relay's host socket on this machine (`PANDACODE_RELAY_SOCKET`, PandaOS
    /// [`DEFAULT_HOST_SOCKET`]): every call and the WebSocket go through it instead of `relay`'s
    /// TCP port, which another local user could take while the relay is down. Only for the
    /// environment's PandaOS relay (pairing), never a connected override; `relay` stays its identity.
    pub host_socket: Option<String>,
}

impl Build {
    pub(crate) fn github(relay: String, client_id: String) -> Self {
        Self { relay, auth: Auth::GitHub { client_id }, tunnel: None, host_socket: None }
    }

    /// A PandaOS relay (pairing) at `relay`, reached directly.
    pub(crate) fn pairing(relay: String) -> Self {
        Self { relay, auth: Auth::Pairing, tunnel: None, host_socket: None }
    }
}

/// Where PandaOS runs `pandaos-relay --host-socket`: the server's own PandaCode host reaches its
/// relay there (mode 0660, the host's group, in the relay's own runtime directory).
pub(crate) const DEFAULT_HOST_SOCKET: &str = "/run/panda-relay/host.sock";

/// A relay on a server reached through `ssh -L` (`tunnel.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SshTarget {
    pub host: String,
    #[serde(default)]
    pub user: String,
    pub port: u16,
    /// The relay's tunnel socket on the server (`--tunnel-socket`); none is
    /// [`DEFAULT_TUNNEL_SOCKET`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
}

/// Where PandaOS runs `pandaos-relay --tunnel-socket` (and writes `--id-file` beside it).
pub(crate) const DEFAULT_TUNNEL_SOCKET: &str = "/run/panda-relay/tunnel.sock";

impl SshTarget {
    /// The server-side socket the tunnel forwards to.
    pub(crate) fn remote_socket(&self) -> &str {
        self.socket.as_deref().unwrap_or(DEFAULT_TUNNEL_SOCKET)
    }

    /// The relay id file beside the socket (`--id-file`, group-readable), read over SSH to
    /// confirm a TCP forward reaches this relay.
    pub(crate) fn remote_id_file(&self) -> String {
        self.beside_socket("relay-id")
    }

    /// The relay's connect secret beside the socket (`--secret-file`, readable by the connect
    /// group), read over SSH and sent with `POST /v1/pair/start` so approval needs no code.
    pub(crate) fn remote_secret_file(&self) -> String {
        self.beside_socket("relay-secret")
    }

    fn beside_socket(&self, name: &str) -> String {
        let socket = self.remote_socket();
        let dir = socket.rsplit_once('/').map_or("", |(dir, _)| dir);
        format!("{dir}/{name}")
    }
}

/// Where a connected PandaOS relay lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Endpoint {
    Url { url: String },
    Ssh(SshTarget),
}

/// The relay this computer switched to (`remote.json` `relay`); none means the build's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayOverride {
    #[serde(default)]
    pub name: String,
    pub endpoint: Endpoint,
}

impl RelayOverride {
    /// The relay it names, or None when the saved endpoint is not acceptable (any more).
    pub(crate) fn build(&self) -> Option<Build> {
        match &self.endpoint {
            Endpoint::Url { url } => Some(Build::pairing(parse_relay_url(url)?)),
            Endpoint::Ssh(target) => {
                let target = validate_ssh(target).ok()?;
                let relay = format!("ssh://{}{}:{}", if target.user.is_empty() { String::new() } else { format!("{}@", target.user) }, target.host, target.port);
                Some(Build { relay, auth: Auth::Pairing, tunnel: Some(target), host_socket: None })
            }
        }
    }

    /// How it is reached, for status: `https`, `http` (loopback) or `ssh`.
    pub(crate) fn via(&self) -> &'static str {
        match &self.endpoint {
            Endpoint::Url { url } if url.starts_with("http://") => "http",
            Endpoint::Url { .. } => "https",
            Endpoint::Ssh(_) => "ssh",
        }
    }
}

/// A host, user and port safe to hand to `ssh` (the PandaOS target rules, never an option).
pub(crate) fn validate_ssh(target: &SshTarget) -> crate::Result<SshTarget> {
    let host = crate::pandaos::validate_host(&target.host)?;
    if host.is_empty() || host.starts_with('-') {
        return Err("Enter the server's host name or address.".into());
    }
    let user = crate::pandaos::validate_ssh_user(&target.user)?;
    let port = crate::pandaos::validate_port(target.port)?;
    let socket = match target.socket.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(socket) => Some(validate_socket_path(socket)?),
    };
    Ok(SshTarget { host, user, port, socket })
}

/// A server socket path safe on `ssh -L` and in `cat`: absolute, at most 104 bytes (the
/// smallest `sun_path`), only `[A-Za-z0-9._/-]`, no `..` and no empty segments.
pub(crate) fn validate_socket_path(path: &str) -> crate::Result<String> {
    const BAD: &str = "The relay socket must be an absolute path like /run/panda-relay/tunnel.sock (letters, digits, . _ - and /).";
    let ok = path.starts_with('/')
        && path.len() <= 104
        && path.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        && path[1..].split('/').all(|segment| !segment.is_empty() && segment != "." && segment != "..");
    if ok { Ok(path.to_owned()) } else { Err(BAD.into()) }
}

/// The process-wide relay override, loaded from `remote.json` at setup and changed only by
/// connecting to (or leaving) a PandaOS relay.
fn override_slot() -> &'static std::sync::RwLock<Option<RelayOverride>> {
    static SLOT: std::sync::OnceLock<std::sync::RwLock<Option<RelayOverride>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(Default::default)
}

pub(crate) fn set_override(relay: Option<RelayOverride>) {
    *override_slot().write().unwrap_or_else(|e| e.into_inner()) = relay;
}

pub(crate) fn current_override() -> Option<RelayOverride> {
    override_slot().read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn setting(name: &str, built: Option<&'static str>) -> Option<String> {
    std::env::var(name).ok().or(built.map(str::to_owned)).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// The relay in use: a connected PandaOS relay first, then the environment/build's relay
/// (through `PANDACODE_RELAY_SOCKET` when set, [`with_host_socket`]).
pub(crate) fn build() -> Option<Build> {
    let over = current_override();
    let build = resolve(
        over.as_ref(),
        setting("PANDACODE_RELAY_URL", option_env!("PANDACODE_RELAY_URL")),
        setting("PANDACODE_GITHUB_CLIENT_ID", option_env!("PANDACODE_GITHUB_CLIENT_ID")),
        setting("PANDACODE_RELAY_AUTH", None),
    )?;
    if over.is_some() {
        return Some(build);
    }
    with_host_socket(build, setting("PANDACODE_RELAY_SOCKET", None))
}

/// `build` reached through the host socket `socket` (`PANDACODE_RELAY_SOCKET`): a PandaOS relay
/// (pairing) only, at a safe absolute path. A socket set for a GitHub relay, or one that does not
/// validate, is "not configured" (logged): never a silent fall back to the TCP port.
pub(crate) fn with_host_socket(build: Build, socket: Option<String>) -> Option<Build> {
    let Some(socket) = socket else { return Some(build) };
    if build.auth != Auth::Pairing || build.tunnel.is_some() {
        eprintln!("PANDACODE_RELAY_SOCKET needs PANDACODE_RELAY_AUTH=pairing (a PandaOS relay on this server).");
        return None;
    }
    match validate_socket_path(&socket) {
        Ok(socket) => Some(Build { host_socket: Some(socket), ..build }),
        Err(error) => {
            eprintln!("PANDACODE_RELAY_SOCKET: {error}");
            None
        }
    }
}

/// `build()` without the process state. An override that no longer validates means "not
/// configured", never a fall back to another relay with this relay's token.
pub(crate) fn resolve(relay_override: Option<&RelayOverride>, relay: Option<String>, client_id: Option<String>, auth: Option<String>) -> Option<Build> {
    if let Some(relay_override) = relay_override {
        return relay_override.build();
    }
    if auth.as_deref().is_some_and(|auth| auth.eq_ignore_ascii_case("pairing")) {
        return Some(Build::pairing(parse_relay_url(&relay?)?));
    }
    parse_build(relay, client_id)
}

pub(crate) fn parse_build(relay: Option<String>, client_id: Option<String>) -> Option<Build> {
    let relay = parse_relay_url(&relay?)?;
    let client_id = client_id?;
    if !client_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') {
        return None;
    }
    Some(Build::github(relay, client_id))
}

/// A relay base URL as `scheme://host[:port]`: HTTPS (the token rides every request), or
/// plain HTTP only on loopback (an SSH tunnel or a local test relay). No credentials, path,
/// query or fragment.
pub(crate) fn parse_relay_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.len() > 2048 || text.contains(char::is_whitespace) {
        return None;
    }
    let url = reqwest::Url::parse(text).ok()?;
    // The parser normalizes addresses (`127.1` → `127.0.0.1`, `[0::1]` → `[::1]`).
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" => loopback,
        _ => false,
    };
    let bare = url.username().is_empty() && url.password().is_none() && matches!(url.path(), "" | "/") && url.query().is_none() && url.fragment().is_none();
    (scheme_ok && bare && url.host_str().is_some_and(|host| !host.is_empty())).then(|| url.origin().ascii_serialization())
}

/// Whether a relay call to `url` may use plain HTTP: only to a loopback literal
/// (`127.0.0.1` or `[::1]`, the same rule as [`parse_relay_url`]); everything else is HTTPS.
/// Not tied to `cfg(test)`: an SSH tunnel's local end and a headless host enrolling at
/// `http://127.0.0.1:8790` need it in release builds.
pub(crate) fn plain_http_allowed(url: &str) -> bool {
    reqwest::Url::parse(url.trim()).is_ok_and(|url| url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
}

/// The WebSocket form of a relay base URL: wss for https, ws for (loopback) http.
pub(crate) fn ws_url(base: &str) -> Option<String> {
    base.strip_prefix("https://").map(|rest| format!("wss://{rest}")).or_else(|| base.strip_prefix("http://").map(|rest| format!("ws://{rest}")))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Account {
    pub id: String,
    pub login: String,
    #[serde(default)]
    pub avatar_url: String,
}

/// Non-secret state in the app data dir. The token and private key are in `secrets.rs`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub host_enabled: bool,
    /// Sends a generic push when a hosted task needs attention or finishes; the relay's bridge
    /// delivers it to the account's phones. Payloads carry counts, never task content.
    #[serde(default)]
    pub notify_enabled: bool,
    /// Lets remote devices pick Full access (no approvals). Off: they get approving modes only.
    #[serde(default)]
    pub remote_full_access: bool,
    #[serde(default)]
    pub account: Option<Account>,
    /// Set once scoped pairing (`grants.rs`) has been set up for this install.
    #[serde(default)]
    pub grants_scoped: bool,
    /// Agents here may use linked computers (docs/machine-orchestration.md).
    #[serde(default)]
    pub orchestration: bool,
    /// Device id → what agents here may do there. Counts only while the device is a target
    /// with the key it was linked under.
    #[serde(default)]
    pub links: std::collections::BTreeMap<String, Link>,
    /// A PandaOS relay this computer switched to; none is the build's PandaCode Connect.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_relay")]
    pub relay: Option<RelayOverride>,
    /// The PandaOS relay this host was enrolled at through that server's root-only admin socket
    /// (`serve --sign-in --relay-token-file`, `host_enroll.rs`): its own relay. Only while still
    /// signed in there does this host apply the Control grants SSH approvals bind (`grants/offers.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_relay: Option<OwnRelay>,
}

/// See [`Settings::own_relay`]: the relay URL and the account its admin socket signed this host in
/// to, the host socket it was reached through and the relay's `proofKey` then. Offers count only on
/// a connection through that socket whose relay proved it holds that key (`attest.rs`); a record
/// from before the socket and key were kept (empty) trusts nothing until the host enrolls again.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwnRelay {
    pub account: String,
    pub relay: String,
    #[serde(default)]
    pub socket: String,
    #[serde(default)]
    pub proof_key: String,
}

impl OwnRelay {
    /// The relay id its account names (`local:<relay id>`, relay/selfhost/server.ts).
    pub(crate) fn relay_id(&self) -> Option<&str> {
        self.account.strip_prefix("local:").filter(|id| !id.is_empty())
    }
}

/// An unreadable `relay` reads as none (logged) instead of losing the whole settings file.
fn lenient_relay<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<RelayOverride>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(None);
    }
    Ok(serde_json::from_value(value).inspect_err(|error| eprintln!("Ignoring an unreadable relay in remote.json: {error}")).ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Access {
    Read,
    Ask,
    Full,
}

impl Access {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "read" => Some(Self::Read),
            "ask" => Some(Self::Ask),
            "full" => Some(Self::Full),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Link {
    pub access: Access,
    /// When the user linked it, in milliseconds.
    #[serde(default)]
    pub at: i64,
    /// The device's public key when it was linked: a link belongs to the computer behind that
    /// key, so a changed (or missing) key makes it count for nothing.
    #[serde(default)]
    pub key: String,
    /// The device's name when it was linked, for Settings once it has left the account. Older
    /// links have none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

impl Link {
    pub(crate) fn counts_for(&self, current_key: &str) -> bool {
        !self.key.is_empty() && self.key == current_key
    }
}

/// Reads the settings, creating the device id once. The first load after scoped pairing
/// shipped keeps the devices of a computer that already allowed remote control at full
/// access (`grants::seed_adopt`; only those in the first presence frame after it), so an
/// upgrade locks nobody out; anything newer waits for approval.
pub(crate) fn load(dir: &Path) -> Settings {
    let path = dir.join(FILE);
    let text = std::fs::read_to_string(&path).ok();
    let mut settings: Settings = text.as_deref().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
    let mut changed = false;
    if uuid::Uuid::parse_str(&settings.device_id).is_err() {
        settings.device_id = uuid::Uuid::new_v4().to_string();
        changed = true;
    }
    if !settings.grants_scoped {
        let upgraded = text.is_some() && settings.account.is_some() && settings.host_enabled;
        let seeded = if upgraded { super::grants::seed_adopt(dir) } else { Ok(()) };
        changed |= seeded.is_ok();
        settings.grants_scoped = seeded.is_ok();
        if let Err(error) = seeded {
            eprintln!("{error}");
        }
    }
    if changed {
        if let Err(error) = save(dir, &settings) {
            eprintln!("Could not save the remote access device id: {error}");
        }
    }
    settings
}

pub(crate) fn save(dir: &Path, settings: &Settings) -> crate::Result<()> {
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    write_atomic(dir, text.as_bytes()).map_err(|e| format!("Could not save remote access settings: {e}"))
}

/// A unique 0600 temp file beside `remote.json`, fsynced, then renamed over it.
// ponytail: same steps as secret_store's private write_atomic; share it if that one is made pub(crate).
fn write_atomic(dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let temp = dir.join(format!("{FILE}.{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let renamed = options
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|_| std::fs::rename(&temp, dir.join(FILE)));
    if renamed.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    renamed
}

/// The stored key, or a new one written once when none (or an unreadable value) is stored.
pub(crate) fn load_or_create_key(stored: Option<String>, write: impl FnOnce(&str) -> crate::Result<()>) -> crate::Result<x25519_dalek::StaticSecret> {
    if let Some(secret) = stored.and_then(|text| super::crypto::decode_secret(&text)) {
        return Ok(secret);
    }
    let secret = super::crypto::generate();
    write(&super::crypto::encode_secret(&secret))?;
    Ok(secret)
}

/// The payload half of a relay token. The signature is the relay's to check.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub(crate) struct Claims {
    pub acct: String,
    pub dev: String,
    pub iat: i64,
    pub exp: i64,
}

pub(crate) fn parse_token(token: &str) -> Option<Claims> {
    let (payload, signature) = token.split_once('.')?;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    if signature.is_empty() || signature.contains('.') || engine.decode(signature).is_err() {
        return None;
    }
    let claims: Claims = serde_json::from_slice(&engine.decode(payload).ok()?).ok()?;
    (claims.exp > claims.iat && !claims.acct.is_empty() && !claims.dev.is_empty()).then_some(claims)
}

/// A token is usable while it is unexpired (`exp` in seconds).
pub(crate) fn token_valid(token: &str, now_seconds: i64) -> bool {
    parse_token(token).is_some_and(|claims| claims.exp > now_seconds)
}

pub(crate) fn device_name() -> String {
    #[cfg(unix)]
    let name = {
        let mut buffer = [0u8; 256];
        // SAFETY: the buffer is valid for its length, and gethostname NUL-terminates within it.
        let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
        let end = buffer.iter().position(|&b| b == 0).unwrap_or(0);
        ok.then(|| String::from_utf8_lossy(&buffer[..end]).into_owned())
    };
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").ok();
    let name = name.unwrap_or_default();
    let name = name.trim().trim_end_matches(".local").chars().filter(|c| !c.is_control()).take(64).collect::<String>();
    if name.is_empty() { "This computer".into() } else { name }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(payload: &str) -> String {
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        format!("{}.{}", engine.encode(payload), engine.encode([7u8; 32]))
    }

    #[test]
    fn tokens_parse_and_expire() {
        let good = token(r#"{"acct":"gh:1","dev":"d1","iat":100,"exp":200}"#);
        assert_eq!(parse_token(&good), Some(Claims { acct: "gh:1".into(), dev: "d1".into(), iat: 100, exp: 200 }));
        assert!(token_valid(&good, 150));
        assert!(!token_valid(&good, 200));
        assert_eq!(parse_token("nodot"), None);
        assert_eq!(parse_token(&format!("{}.", token(r#"{"acct":"a","dev":"d","iat":1,"exp":2}"#).split('.').next().unwrap())), None);
        assert_eq!(parse_token(&token(r#"{"acct":"","dev":"d","iat":1,"exp":2}"#)), None);
        assert_eq!(parse_token(&token("not json")), None);
    }

    #[test]
    fn tokens_refresh_in_their_last_week() {
        let day = 24 * 3600;
        let t = token(&format!(r#"{{"acct":"gh:1","dev":"d1","iat":0,"exp":{}}}"#, 30 * day));
        assert!(!needs_refresh(&t, 0));
        assert!(!needs_refresh(&t, 23 * day));
        assert!(needs_refresh(&t, 23 * day + 1));
        assert!(!needs_refresh("garbage", 0));
    }

    #[test]
    fn an_existing_key_is_never_replaced() {
        let written = std::cell::Cell::new(false);
        let write = |_: &str| {
            written.set(true);
            Ok(())
        };
        let existing = super::super::crypto::generate();
        let kept = load_or_create_key(Some(super::super::crypto::encode_secret(&existing)), write).unwrap();
        assert_eq!(kept.to_bytes(), existing.to_bytes());
        assert!(!written.get());
        load_or_create_key(None, write).unwrap();
        assert!(written.get());
    }

    #[test]
    fn build_config_needs_https_and_a_client_id() {
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(parse_build(some("https://relay.example/"), some("Iv1.abc")), Some(Build::github("https://relay.example".into(), "Iv1.abc".into())));
        assert_eq!(parse_build(some("http://relay.example"), some("Iv1.abc")), None);
        assert_eq!(parse_build(some("https://relay.example"), None), None);
        assert_eq!(parse_build(None, some("x")), None);
        assert_eq!(parse_build(some("https://relay.example"), some("bad id")), None);
    }

    #[test]
    fn relay_urls_are_https_or_loopback_http_without_credentials() {
        assert_eq!(parse_relay_url("https://relay.example/").as_deref(), Some("https://relay.example"));
        assert_eq!(parse_relay_url("https://Relay.Example:8443").as_deref(), Some("https://relay.example:8443"));
        assert_eq!(parse_relay_url("http://127.0.0.1:8790/").as_deref(), Some("http://127.0.0.1:8790"));
        assert_eq!(parse_relay_url("http://[::1]:8790").as_deref(), Some("http://[::1]:8790"));
        for refused in [
            "http://relay.example",
            "http://10.0.0.2:8790",
            "http://localhost:8790",
            "http://127.0.0.2:8790",
            "http://127.0.0.1.evil.example",
            "https://user@relay.example",
            "https://user:pw@relay.example",
            "http://u@127.0.0.1:8790",
            "https://relay.example/path",
            "https://relay.example/?q=1",
            "https://relay.example/#x",
            "wss://relay.example",
            "ftp://relay.example",
            "https://",
            "relay.example",
            "https://relay example",
            "",
        ] {
            assert_eq!(parse_relay_url(refused), None, "{refused}");
        }
        assert_eq!(parse_build(Some("http://127.0.0.1:9".into()), Some("Iv1.a".into())).map(|b| b.relay), Some("http://127.0.0.1:9".into()));
        assert_eq!(ws_url("https://relay.example:8443").as_deref(), Some("wss://relay.example:8443"));
        assert_eq!(ws_url("http://127.0.0.1:8790").as_deref(), Some("ws://127.0.0.1:8790"));
        assert_eq!(ws_url("ssh://a@b:22"), None);
    }

    #[test]
    fn an_override_wins_and_pairing_needs_no_client_id() {
        let some = |s: &str| Some(s.to_owned());
        let github = resolve(None, some("https://connect.example"), some("Iv1.a"), None).unwrap();
        assert_eq!(github.auth, Auth::GitHub { client_id: "Iv1.a".into() });
        let pairing = resolve(None, some("https://pandaos.example"), None, some("pairing")).unwrap();
        assert_eq!((pairing.relay.as_str(), &pairing.auth), ("https://pandaos.example", &Auth::Pairing));
        assert_eq!(resolve(None, some("http://pandaos.example"), None, some("pairing")), None);
        let over = RelayOverride { name: "Lab".into(), endpoint: Endpoint::Url { url: "https://lab.example".into() } };
        let used = resolve(Some(&over), some("https://connect.example"), some("Iv1.a"), None).unwrap();
        assert_eq!((used.relay.as_str(), &used.auth, used.tunnel.is_none()), ("https://lab.example", &Auth::Pairing, true));
        assert_eq!(over.via(), "https");
        // A saved override that no longer validates never falls back to another relay.
        let broken = RelayOverride { name: String::new(), endpoint: Endpoint::Url { url: "http://lab.example".into() } };
        assert_eq!(resolve(Some(&broken), some("https://connect.example"), some("Iv1.a"), None), None);
        let ssh = RelayOverride { name: "Box".into(), endpoint: Endpoint::Ssh(SshTarget { host: "box.example".into(), user: "panda".into(), port: 2222, socket: None }) };
        let tunneled = ssh.build().unwrap();
        assert_eq!((tunneled.relay.as_str(), ssh.via()), ("ssh://panda@box.example:2222", "ssh"));
        assert_eq!(tunneled.tunnel.as_ref().map(|t| t.port), Some(2222));
        for host in ["-oProxyCommand=x", "", "a b", "box.example;rm"] {
            let bad = RelayOverride { name: String::new(), endpoint: Endpoint::Ssh(SshTarget { host: host.into(), user: "panda".into(), port: 22, socket: None }) };
            assert_eq!(bad.build(), None, "{host}");
        }
        let bad_user = SshTarget { host: "box.example".into(), user: "-l".into(), port: 22, socket: None };
        assert!(validate_ssh(&bad_user).is_err());
        assert!(validate_ssh(&SshTarget { host: "box.example".into(), user: "p".into(), port: 0, socket: None }).is_err());
    }

    #[test]
    fn plain_http_only_reaches_loopback_literals() {
        for allowed in ["http://127.0.0.1:8790", "http://127.0.0.1:8790/v1/relay", "http://[::1]:9", "http://127.1:5"] {
            assert!(plain_http_allowed(allowed), "{allowed}");
        }
        for refused in ["https://127.0.0.1:8790", "http://localhost:8790", "http://127.0.0.2", "http://10.0.0.1", "http://relay.example", "http://127.0.0.1.evil.example", "ws://127.0.0.1:1", "", "garbage"] {
            assert!(!plain_http_allowed(refused), "{refused}");
        }
    }

    #[test]
    fn ssh_relay_sockets_are_plain_absolute_paths() {
        let target = |socket: Option<&str>| SshTarget { host: "box.example".into(), user: "panda".into(), port: 22, socket: socket.map(str::to_owned) };
        let default = validate_ssh(&target(None)).unwrap();
        assert_eq!((default.remote_socket(), default.remote_id_file().as_str()), (DEFAULT_TUNNEL_SOCKET, "/run/panda-relay/relay-id"));
        assert_eq!(validate_ssh(&target(Some("  "))).unwrap().socket, None, "blank is the default");
        let custom = validate_ssh(&target(Some("/srv/relay/t.sock"))).unwrap();
        assert_eq!((custom.remote_socket(), custom.remote_id_file().as_str()), ("/srv/relay/t.sock", "/srv/relay/relay-id"));
        assert_eq!((default.remote_secret_file().as_str(), custom.remote_secret_file().as_str()), ("/run/panda-relay/relay-secret", "/srv/relay/relay-secret"));
        for bad in ["relative/t.sock", "/run/a b.sock", "/run/$(id).sock", "/run/x;rm", "/run/../etc/passwd", "/run//x", "/run/x:1", "/run/`x`", "/", &format!("/{}", "a".repeat(110))] {
            assert!(validate_ssh(&target(Some(bad))).is_err(), "{bad}");
        }
        let saved: Endpoint = serde_json::from_str(r#"{"kind":"ssh","host":"box.example","user":"panda","port":22,"socket":"/srv/relay/t.sock"}"#).unwrap();
        assert_eq!(saved, Endpoint::Ssh(custom.clone()));
        assert!(!serde_json::to_string(&Endpoint::Ssh(default)).unwrap().contains("socket"), "the default is not written");
    }

    #[test]
    fn the_relay_override_round_trips_through_remote_json() {
        let dir = std::env::temp_dir().join(format!("pandacode-remote-relay-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = load(&dir);
        assert_eq!(first.relay, None);
        assert!(!std::fs::read_to_string(dir.join(FILE)).unwrap().contains("\"relay\""), "no override is not written");
        for endpoint in [Endpoint::Url { url: "https://lab.example".into() }, Endpoint::Ssh(SshTarget { host: "box.example".into(), user: "panda".into(), port: 22, socket: None })] {
            let relay = RelayOverride { name: "Lab".into(), endpoint };
            save(&dir, &Settings { relay: Some(relay.clone()), ..first.clone() }).unwrap();
            assert_eq!(load(&dir).relay, Some(relay));
        }
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("\"kind\": \"ssh\"") && text.contains("\"host\": \"box.example\""), "{text}");
        let parsed: Settings = serde_json::from_str(r#"{"relay":{"name":"Lab","endpoint":{"kind":"url","url":"https://lab.example"}}}"#).unwrap();
        assert_eq!(parsed.relay.unwrap().build().unwrap().relay, "https://lab.example");
        let odd: Settings = serde_json::from_str(r#"{"deviceId":"x","hostEnabled":true,"relay":{"endpoint":{"kind":"carrier-pigeon"}}}"#).unwrap();
        assert!(odd.host_enabled && odd.relay.is_none(), "an unreadable relay keeps the rest");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_keep_one_device_id_and_default_host_off() {
        let dir = std::env::temp_dir().join(format!("pandacode-remote-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = load(&dir);
        assert!(!first.host_enabled && !first.remote_full_access);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        save(&dir, &Settings { remote_full_access: true, ..first.clone() }).unwrap();
        assert!(load(&dir).remote_full_access);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp files left behind");
        assert!(first.account.is_none());
        assert_eq!(load(&dir).device_id, first.device_id);
        let parsed: Settings = serde_json::from_str(r#"{"deviceId":"x","hostEnabled":true,"account":{"id":"gh:1","login":"a","avatarUrl":"u"},"trusted":{"old-device":"old-key"}}"#).unwrap();
        assert!(parsed.host_enabled);
        assert_eq!(parsed.account.as_ref().unwrap().avatar_url, "u");
        assert!(serde_json::to_value(&parsed).unwrap().get("trusted").is_none());
        assert!(!parsed.orchestration && parsed.links.is_empty(), "orchestration is off by default");
        let linked: Settings = serde_json::from_str(r#"{"orchestration":true,"links":{"d1":{"access":"full","at":5,"key":"k1"}}}"#).unwrap();
        assert_eq!(linked.links["d1"], Link { access: Access::Full, at: 5, key: "k1".into(), name: String::new() });
        assert!(serde_json::to_string(&linked).unwrap().contains(r#""links":{"d1":{"access":"full","at":5,"key":"k1"}}"#));
        assert!(serde_json::from_str::<Settings>(r#"{"links":{"d1":{"access":"root"}}}"#).is_err());
        let named = Link { name: "Studio".into(), ..linked.links["d1"].clone() };
        assert_eq!(serde_json::from_str::<Link>(&serde_json::to_string(&named).unwrap()).unwrap().name, "Studio");
        assert_eq!((Access::parse("ask"), Access::parse("admin")), (Some(Access::Ask), None));
        assert!(linked.links["d1"].counts_for("k1") && !linked.links["d1"].counts_for("k2"), "a changed key drops the link");
        let keyless: Settings = serde_json::from_str(r#"{"links":{"d1":{"access":"ask"}}}"#).unwrap();
        assert!(!keyless.links["d1"].counts_for(""), "a link saved without a key counts for nothing");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_an_upgraded_host_adopts_its_devices() {
        let dir = |text: Option<&str>| {
            let dir = std::env::temp_dir().join(format!("pandacode-remote-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(text) = text {
                std::fs::write(dir.join(FILE), text).unwrap();
            }
            dir
        };
        let grants = |dir: &Path| dir.join("connect-grants.json").exists();
        let fresh = dir(None);
        assert!(load(&fresh).grants_scoped && !grants(&fresh));
        let signed_in_off = dir(Some(r#"{"deviceId":"9b4f6f0e-6a53-4a38-9d6a-2f5a6b1b6a10","account":{"id":"gh:1","login":"a"}}"#));
        assert!(load(&signed_in_off).grants_scoped && !grants(&signed_in_off));
        let upgraded = dir(Some(r#"{"deviceId":"9b4f6f0e-6a53-4a38-9d6a-2f5a6b1b6a10","hostEnabled":true,"account":{"id":"gh:1","login":"a"}}"#));
        assert!(load(&upgraded).grants_scoped && grants(&upgraded));
        let later = dir(Some(r#"{"deviceId":"9b4f6f0e-6a53-4a38-9d6a-2f5a6b1b6a10","hostEnabled":true,"grantsScoped":true,"account":{"id":"gh:1","login":"a"}}"#));
        assert!(load(&later).grants_scoped && !grants(&later));
        for dir in [fresh, signed_in_off, upgraded, later] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
