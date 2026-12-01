//! In-app SSH host-key confirmation for the PandaOS relay tunnel (docs/pandaos.md "Trusting the
//! server's SSH host key", docs/ipc.md).
//!
//! The tunnel's `ssh` always runs with `BatchMode=yes` and `StrictHostKeyChecking=yes` (on the
//! command line, so a `StrictHostKeyChecking accept-new` or `no` in the user's `~/.ssh/config` cannot
//! loosen it): it never asks and never accepts a key it does not know, so it fails with `host_key_unknown:` (or `host_key_changed:`) for a fresh or
//! reinstalled server. The dialog then calls [`remote_relay_host_key_scan`], which fetches the
//! server's keys with `ssh-keyscan`, keeps the one `ssh` would use (ed25519 first, as OpenSSH's
//! default order), and compares it with every known_hosts file `ssh -G` names. The user compares
//! its SHA256 fingerprint with the one the server console shows; only their Trust click calls
//! [`remote_relay_host_key_trust`], which appends exactly that scanned key (by scan id, never a key
//! sent from the page) to the user's known_hosts and refuses when the host already has a different
//! key. A changed key is never replaced silently: the scan says `changed` and lists the saved
//! entries, and only after the user confirms the new fingerprint in a second step does
//! [`remote_relay_host_key_replace`] remove the stale entries for that host from the user's
//! known_hosts files (keeping a `.old` backup, as `ssh-keygen -R` does) and add the scanned key.
//! Revoked keys, entries in system-wide files and wildcard entries are never edited.
//! Nothing here uses `StrictHostKeyChecking=accept-new` (tunnel_tests.rs and server_setup_tests.rs
//! assert every `ssh` argv passes `StrictHostKeyChecking=yes`).
//!
//! A host reached through `ProxyJump` or `ProxyCommand` is not scanned: `ssh-keyscan` cannot use
//! the proxy, so it would ask a different machine (or none) and show a key `ssh` never sees.
use super::config::{self, SshTarget};
use crate::Result;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Seconds `ssh-keyscan` waits for the server.
const KEYSCAN_TIMEOUT_SECS: u64 = 10;
/// How long a scan can be trusted after it was shown.
const SCAN_TTL: Duration = Duration::from_secs(600);
/// Scans kept at once; the oldest goes first.
const PENDING_MAX: usize = 8;
/// The largest public key blob accepted (an RSA-16384 key is about 2 KiB).
const BLOB_MAX: usize = 8192;
/// Key types by preference: OpenSSH's default `HostKeyAlgorithms` order, so the key kept is the
/// one `ssh` negotiates with a server that has several.
const PREFERRED: [&str; 5] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "ssh-rsa",
];

/// A server public host key: its algorithm name and the decoded wire blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostKey {
    pub kind: String,
    pub blob: Vec<u8>,
}

impl HostKey {
    /// `kind` and base64 as a known_hosts or `ssh-keyscan` line has them; the blob must name the
    /// same algorithm in its first field.
    pub(crate) fn parse(kind: &str, encoded: &str) -> Option<Self> {
        if !PREFERRED.contains(&kind) {
            return None;
        }
        let blob = STANDARD
            .decode(encoded)
            .ok()
            .filter(|blob| blob.len() <= BLOB_MAX)?;
        let len = u32::from_be_bytes(blob.get(..4)?.try_into().ok()?) as usize;
        (blob.get(4..4 + len)? == kind.as_bytes()).then(|| Self {
            kind: kind.to_owned(),
            blob,
        })
    }

    /// `SHA256:<base64, no padding>`, as `ssh-keygen -l` and the server console print it.
    pub(crate) fn fingerprint(&self) -> String {
        format!(
            "SHA256:{}",
            STANDARD_NO_PAD.encode(Sha256::digest(&self.blob))
        )
    }

    /// The short type name `ssh` prints (ED25519, ECDSA, RSA).
    pub(crate) fn label(&self) -> &'static str {
        match self.kind.as_str() {
            "ssh-ed25519" => "ED25519",
            "ssh-rsa" => "RSA",
            _ => "ECDSA",
        }
    }

    fn rank(&self) -> usize {
        PREFERRED
            .iter()
            .position(|kind| *kind == self.kind)
            .unwrap_or(PREFERRED.len())
    }
}

/// The keys in `ssh-keyscan` output (`host kind base64` lines; `#` lines are comments). Lines that
/// do not parse are skipped; duplicates are dropped.
pub(crate) fn parse_keyscan(output: &str) -> Vec<HostKey> {
    let mut keys: Vec<HostKey> = Vec::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let mut fields = line.split_whitespace();
        let (Some(_host), Some(kind), Some(encoded)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if let Some(key) = HostKey::parse(kind, encoded) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

/// The key `ssh` would use: the most preferred type the server offered.
pub(crate) fn preferred(keys: &[HostKey]) -> Option<&HostKey> {
    keys.iter().min_by_key(|key| key.rank())
}

/// The name known_hosts files store for `host` on `port`: the bare host on 22, else `[host]:port`.
pub(crate) fn known_name(host: &str, port: u16) -> String {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

/// What the known_hosts files say about a host and its scanned key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Known {
    /// No entry names this host: it may be trusted after the user compares the fingerprint.
    Unknown,
    /// An entry already holds the scanned key.
    Matches,
    /// Entries name this host with other keys (`file:line` each): never replaced from the app.
    Changed(Vec<String>),
    /// The scanned key is marked `@revoked`.
    Revoked(Vec<String>),
}

/// Looks `name` up in one known_hosts file's `content` (`label` names the file in the result),
/// for any of `keys`. Hashed (`|1|salt|hash`) and plain entries, wildcards and `!` negations count;
/// `@cert-authority` lines are skipped.
pub(crate) fn lookup(content: &str, label: &str, name: &str, keys: &[HostKey]) -> Known {
    let (mut matched, mut other, mut revoked) = (false, Vec::new(), Vec::new());
    for (index, line) in content.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace().peekable();
        let marker = fields.next_if(|field| field.starts_with('@'));
        let (Some(hosts), Some(kind), Some(encoded)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if marker == Some("@cert-authority") || !hosts_match(hosts, name) {
            continue;
        }
        let at = format!("{label}:{}", index + 1);
        let key = HostKey::parse(kind, encoded);
        let same = key.as_ref().is_some_and(|key| keys.contains(key));
        match (marker, same) {
            (Some("@revoked"), true) => revoked.push(at),
            (Some(_), _) => {}
            (None, true) => matched = true,
            (None, false) => other.push(at),
        }
    }
    if !revoked.is_empty() {
        Known::Revoked(revoked)
    } else if matched {
        Known::Matches
    } else if !other.is_empty() {
        Known::Changed(other)
    } else {
        Known::Unknown
    }
}

/// Combines the answers of several files: revoked, then a match, then another key, else unknown.
pub(crate) fn combine(answers: impl IntoIterator<Item = Known>) -> Known {
    let (mut matched, mut other, mut revoked) = (false, Vec::new(), Vec::new());
    for answer in answers {
        match answer {
            Known::Unknown => {}
            Known::Matches => matched = true,
            Known::Changed(lines) => other.extend(lines),
            Known::Revoked(lines) => revoked.extend(lines),
        }
    }
    if !revoked.is_empty() {
        Known::Revoked(revoked)
    } else if matched {
        Known::Matches
    } else if !other.is_empty() {
        Known::Changed(other)
    } else {
        Known::Unknown
    }
}

/// Whether a known_hosts host field names `name`: a hashed entry, or comma-separated patterns
/// where a matching `!pattern` excludes the line.
fn hosts_match(field: &str, name: &str) -> bool {
    if let Some(rest) = field.strip_prefix("|1|") {
        return hashed_match(rest, name);
    }
    let mut hit = false;
    for pattern in field.split(',') {
        let (negated, pattern) = match pattern.strip_prefix('!') {
            Some(pattern) => (true, pattern),
            None => (false, pattern),
        };
        if glob(&pattern.to_ascii_lowercase(), name) {
            if negated {
                return false;
            }
            hit = true;
        }
    }
    hit
}

/// `salt|hash`, both base64: HMAC-SHA1(salt, name) == hash.
fn hashed_match(rest: &str, name: &str) -> bool {
    let Some((salt, hash)) = rest.split_once('|') else {
        return false;
    };
    let (Ok(salt), Ok(hash)) = (STANDARD.decode(salt), STANDARD.decode(hash)) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<sha1::Sha1>::new_from_slice(&salt) else {
        return false;
    };
    mac.update(name.as_bytes());
    mac.verify_slice(&hash).is_ok()
}

/// `*` and `?` wildcards, as ssh's `match_pattern`.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(at) = star {
            pi = at + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// The known_hosts line for `key`: plain `name kind base64`, or hashed with `salt` (20 bytes, as
/// `ssh-keygen -H` writes).
pub(crate) fn entry(name: &str, key: &HostKey, salt: Option<&[u8]>) -> String {
    let host = match salt {
        None => name.to_owned(),
        Some(salt) => {
            let mut mac =
                Hmac::<sha1::Sha1>::new_from_slice(salt).expect("HMAC takes any key length");
            mac.update(name.as_bytes());
            format!(
                "|1|{}|{}",
                STANDARD.encode(salt),
                STANDARD.encode(mac.finalize().into_bytes())
            )
        }
    };
    format!("{host} {} {}", key.kind, STANDARD.encode(&key.blob))
}

/// Appends `line` to the known_hosts file at `path`, making its directory (`0700`) and the file
/// (`0600`) when missing, and starting on a fresh line.
pub(crate) fn append(path: &Path, line: &str) -> Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        if !dir.exists() {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
                .create(dir)
                .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
    }
    let needs_newline = std::fs::read(path)
        .map(|bytes| bytes.last().is_some_and(|b| *b != b'\n'))
        .unwrap_or(false);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let text = format!("{}{line}\n", if needs_newline { "\n" } else { "" });
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// What `ssh -G` resolves for a destination: the real host and port, the known_hosts name (a
/// `HostKeyAlias` wins), the files to check and whether new entries are hashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub hostname: String,
    pub port: u16,
    pub name: String,
    pub user_files: Vec<PathBuf>,
    pub global_files: Vec<PathBuf>,
    pub hash: bool,
    /// `ProxyJump` or `ProxyCommand` from the SSH config (the option's name), when one is set.
    pub proxy: Option<&'static str>,
}

/// Reads `ssh -G` output (`key value` lines); anything missing falls back to the target and the
/// OpenSSH defaults (`~/.ssh/known_hosts`, `/etc/ssh/ssh_known_hosts`).
pub(crate) fn parse_ssh_g(output: &str, target: &SshTarget, home: &Path) -> Resolved {
    let value = |key: &str| {
        output.lines().find_map(|line| {
            line.split_once(' ')
                .filter(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.trim().to_owned())
        })
    };
    let files = |key: &str| -> Vec<PathBuf> {
        value(key)
            .map(|list| {
                list.split_whitespace()
                    .filter(|path| !path.contains('%') && !path.eq_ignore_ascii_case("none"))
                    .map(|path| expand(path, home))
                    .collect()
            })
            .unwrap_or_default()
    };
    let hostname = value("hostname")
        .filter(|h| safe_host(h))
        .unwrap_or_else(|| {
            target
                .host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned()
        })
        .to_ascii_lowercase();
    let port = value("port")
        .and_then(|p| p.parse().ok())
        .filter(|p| *p != 0)
        .unwrap_or(target.port);
    let alias = value("hostkeyalias")
        .filter(|alias| !alias.is_empty() && !alias.eq_ignore_ascii_case("none"));
    let name = alias
        .map(|alias| alias.to_ascii_lowercase())
        .unwrap_or_else(|| known_name(&hostname, port));
    let mut user_files = files("userknownhostsfile");
    if user_files.is_empty() {
        user_files.push(home.join(".ssh").join("known_hosts"));
    }
    let mut global_files = files("globalknownhostsfile");
    if global_files.is_empty() && value("globalknownhostsfile").is_none() {
        global_files.push(PathBuf::from("/etc/ssh/ssh_known_hosts"));
    }
    let hash = value("hashknownhosts").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
    let set = |key: &str| value(key).is_some_and(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"));
    let proxy = if set("proxyjump") {
        Some("ProxyJump")
    } else if set("proxycommand") {
        Some("ProxyCommand")
    } else {
        None
    };
    Resolved {
        hostname,
        port,
        name,
        user_files,
        global_files,
        hash,
        proxy,
    }
}

/// The error for a host `ssh` reaches through a proxy: `ssh-keyscan` would connect directly and
/// could show a key `ssh` never sees, so nothing is scanned.
pub(crate) fn proxy_refusal(resolved: &Resolved) -> Option<String> {
    resolved.proxy.map(|option| format!(
        "Your SSH config reaches {} through {option}, and PandaCode can't fetch the server's SSH key through it, so it didn't check the key. Connect to the server once with ssh in a terminal (it shows the key's fingerprint to compare with `{}` on the server), then choose Check again.",
        resolved.name, "panda-connect info"
    ))
}

fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

/// A host safe to pass to `ssh-keyscan` after `--`: no option, no spaces or shell syntax.
fn safe_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:_[]".contains(c))
}

/// The known_hosts verdict for `name` and `keys` over `files` (a missing file says nothing).
fn check_files(files: &[PathBuf], name: &str, keys: &[HostKey]) -> Known {
    combine(
        files
            .iter()
            .map(|file| match std::fs::read_to_string(file) {
                Ok(content) => lookup(&content, &display(file), name, keys),
                Err(_) => Known::Unknown,
            }),
    )
}

/// A path as the user knows it (`~/.ssh/known_hosts`).
fn display(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// What a scan lets the user do with the key it showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// No entry for the host: add the key ([`remote_relay_host_key_trust`]).
    Trust,
    /// Other keys are saved for the host: replace them ([`remote_relay_host_key_replace`]).
    Replace,
}

/// A scan the user may act on: exactly the key that was shown.
struct Scan {
    id: String,
    resolved: Resolved,
    key: HostKey,
    action: Action,
    at: Instant,
}

fn pending() -> &'static std::sync::Mutex<Vec<Scan>> {
    static PENDING: std::sync::OnceLock<std::sync::Mutex<Vec<Scan>>> = std::sync::OnceLock::new();
    PENDING.get_or_init(Default::default)
}

fn remember(scan: Scan) {
    let mut list = pending().lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|s| s.at.elapsed() < SCAN_TTL && s.resolved.name != scan.resolved.name);
    if list.len() >= PENDING_MAX {
        list.remove(0);
    }
    list.push(scan);
}

/// The fingerprint of live scan `id` for `action`, leaving the scan in place.
fn peek_fingerprint(id: &str, action: Action) -> Option<String> {
    let list = pending().lock().unwrap_or_else(|e| e.into_inner());
    list.iter().find(|scan| scan.id == id && scan.action == action && scan.at.elapsed() < SCAN_TTL).map(|scan| scan.key.fingerprint())
}

fn take(id: &str, action: Action) -> Option<Scan> {
    let mut list = pending().lock().unwrap_or_else(|e| e.into_inner());
    let index = list.iter().position(|scan| scan.id == id && scan.action == action)?;
    let scan = list.remove(index);
    (scan.at.elapsed() < SCAN_TTL).then_some(scan)
}

/// Runs `program args` (no stdin, sanitized environment) within `timeout`.
async fn run(program: &str, args: &[String], timeout: Duration) -> Result<std::process::Output> {
    let mut command = tokio::process::Command::new(program);
    crate::child_env::sanitize(&mut command);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| "The server did not send its SSH host key in time.".to_string())?
        .map_err(super::tunnel::spawn_error)
}

fn program(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

/// `ssh -G -p <port> -- <dest>`: the effective settings, without connecting.
async fn resolve(target: &SshTarget) -> Result<Resolved> {
    let args = vec![
        "-G".to_owned(),
        "-p".to_owned(),
        target.port.to_string(),
        "--".to_owned(),
        super::tunnel::destination(target),
    ];
    let output = run(&program("ssh"), &args, Duration::from_secs(5)).await?;
    let home = dirs::home_dir().ok_or("Could not find your home folder for ~/.ssh/known_hosts.")?;
    let text = if output.status.success() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        String::new()
    };
    Ok(parse_ssh_g(&text, target, &home))
}

/// `ssh-keyscan -T 10 -p <port> -- <host>` argv.
pub(crate) fn keyscan_argv(resolved: &Resolved) -> Vec<String> {
    [
        "-T".to_owned(),
        KEYSCAN_TIMEOUT_SECS.to_string(),
        "-p".to_owned(),
        resolved.port.to_string(),
        "--".to_owned(),
        resolved.hostname.clone(),
    ]
    .into()
}

fn target_of(endpoint: Value) -> Result<SshTarget> {
    match serde_json::from_value::<config::Endpoint>(endpoint) {
        Ok(config::Endpoint::Ssh(target)) => config::validate_ssh(&target),
        _ => Err("Enter the server's SSH host, user and port.".into()),
    }
}

/// The scan reply: `status` is `unknown` (may be trusted with `scanId`), `known` (already
/// trusted), `changed` (`conflicts` lists the saved entries; with `scanId` when PandaCode can
/// replace them after the user confirms, else `replaceBlocker` says why not) or `revoked` (never).
fn reply(
    status: &str,
    scan_id: Option<&str>,
    resolved: &Resolved,
    key: &HostKey,
    conflicts: &[String],
    replace_blocker: Option<&str>,
) -> Value {
    let file = resolved
        .user_files
        .first()
        .map(|f| display(f))
        .unwrap_or_default();
    json!({
        "status": status, "scanId": scan_id, "host": resolved.name, "keyType": key.label(), "algorithm": key.kind,
        "fingerprint": key.fingerprint(), "knownHostsFile": file, "conflicts": conflicts,
        "removeCommand": format!("ssh-keygen -R \"{}\"", resolved.name), "expiresIn": SCAN_TTL.as_secs(),
        "replaceable": status == "changed" && scan_id.is_some(), "replaceBlocker": replace_blocker,
    })
}

/// Fetches the server's SSH host key for `endpoint` (`{ kind: "ssh", host, user, port }`) and says
/// whether this computer already trusts it. Nothing is written.
#[tauri::command]
pub async fn remote_relay_host_key_scan(endpoint: Value) -> Result<Value> {
    let target = target_of(endpoint)?;
    let resolved = resolve(&target).await?;
    if let Some(refusal) = proxy_refusal(&resolved) {
        super::diagnostics::record("tunnel.hostkey", "Did not scan: the host is reached through a proxy");
        return Err(refusal);
    }
    let output = run(
        &program("ssh-keyscan"),
        &keyscan_argv(&resolved),
        Duration::from_secs(KEYSCAN_TIMEOUT_SECS + 5),
    )
    .await?;
    let keys = parse_keyscan(&String::from_utf8_lossy(&output.stdout));
    let Some(key) = preferred(&keys).cloned() else {
        return Err(format!(
            "Could not fetch the SSH host key from {}:{}. Check the host and port, then try again.",
            resolved.hostname, resolved.port
        ));
    };
    let files: Vec<PathBuf> = resolved
        .user_files
        .iter()
        .chain(&resolved.global_files)
        .cloned()
        .collect();
    super::diagnostics::record("tunnel.hostkey", "Fetched the server's SSH host key");
    Ok(match check_files(&files, &resolved.name, &keys) {
        Known::Matches => reply("known", None, &resolved, &key, &[], None),
        Known::Revoked(lines) => reply("revoked", None, &resolved, &key, &lines, None),
        Known::Changed(lines) => match replace_blocker(&resolved, &key) {
            Some(why) => reply("changed", None, &resolved, &key, &lines, Some(&why)),
            None => offer("changed", Action::Replace, resolved, key, &lines),
        },
        Known::Unknown => offer("unknown", Action::Trust, resolved, key, &[]),
    })
}

/// A reply with a fresh scan id, remembered for `action`.
fn offer(status: &str, action: Action, resolved: Resolved, key: HostKey, conflicts: &[String]) -> Value {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let value = reply(status, Some(&id), &resolved, &key, conflicts, None);
    remember(Scan { id, resolved, key, action, at: Instant::now() });
    value
}

/// Trusts the key scan `scanId` showed: appends it to the user's known_hosts (hashed when
/// `HashKnownHosts yes`). Refused when the scan is unknown or expired, or when the host now has a
/// different key: a changed key is never replaced from the app.
#[tauri::command]
pub async fn remote_relay_host_key_trust(scan_id: String) -> Result<Value> {
    let scan = take(&scan_id, Action::Trust).ok_or(EXPIRED)?;
    trust(&scan.resolved, &scan.key, &salt())
}

const EXPIRED: &str = "That host key check expired. Check the server's key again.";

/// Replaces the saved keys of the host scan `scanId` showed as `changed` with the scanned key,
/// after the user typed (or pasted) `typed`: at least the last [`MIN_TYPED_FINGERPRINT`] characters
/// of the new key's fingerprint as `panda-connect info` prints it on the server, which must be the end
/// of the scanned key's ([`typed_matches`]). A mismatch leaves the scan in place to type again
/// ([`HOST_KEY_MISMATCH`]). Removes only that host's entries from the user's known_hosts files, keeping
/// each file's previous content as `<file>.old`, then adds the key. Refused when the scan is unknown,
/// expired or not a changed key, or when the saved keys cannot be edited from here.
#[tauri::command]
pub async fn remote_relay_host_key_replace(scan_id: String, typed: String) -> Result<Value> {
    let fingerprint = peek_fingerprint(&scan_id, Action::Replace).ok_or(EXPIRED)?;
    typed_matches(&fingerprint, &typed)?;
    let scan = take(&scan_id, Action::Replace).ok_or(EXPIRED)?;
    replace(&scan.resolved, &scan.key, &salt())
}

/// The fewest characters of the new fingerprint the user must type before a saved key is replaced.
pub(crate) const MIN_TYPED_FINGERPRINT: usize = 8;
/// The kind of a replace refused because the typed characters are too few or not the scanned key's.
pub(crate) const HOST_KEY_MISMATCH: &str = "host_key_mismatch";

/// Ok when `typed` (spaces ignored, an optional `SHA256:` prefix) is at least [`MIN_TYPED_FINGERPRINT`]
/// characters and ends `fingerprint` (`SHA256:<base64>`), compared exactly: base64 is case-sensitive.
pub(crate) fn typed_matches(fingerprint: &str, typed: &str) -> Result<()> {
    let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    let typed = typed.strip_prefix("SHA256:").or_else(|| typed.strip_prefix("sha256:")).unwrap_or(&typed);
    let body = fingerprint.strip_prefix("SHA256:").unwrap_or(fingerprint);
    if typed.chars().count() < MIN_TYPED_FINGERPRINT {
        return Err(format!("{HOST_KEY_MISMATCH}: Type at least the last {MIN_TYPED_FINGERPRINT} characters of the fingerprint panda-connect info prints on the server."));
    }
    if !body.ends_with(typed) {
        return Err(format!("{HOST_KEY_MISMATCH}: That is not the end of the key the server sent. Check what panda-connect info prints on the server's own console; if it really differs, someone may be intercepting the connection, so don't replace the key."));
    }
    Ok(())
}

fn salt() -> [u8; 20] {
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let mut salt = [0u8; 20];
    salt[..16].copy_from_slice(a.as_bytes());
    salt[16..].copy_from_slice(&b.as_bytes()[..4]);
    salt
}

/// Re-checks every known_hosts file, then appends `key` for `resolved.name` to the first user file.
pub(crate) fn trust(resolved: &Resolved, key: &HostKey, salt: &[u8]) -> Result<Value> {
    let file = resolved
        .user_files
        .first()
        .ok_or("No known_hosts file is configured for ssh.")?;
    let files: Vec<PathBuf> = resolved
        .user_files
        .iter()
        .chain(&resolved.global_files)
        .cloned()
        .collect();
    match check_files(&files, &resolved.name, std::slice::from_ref(key)) {
        Known::Matches => {}
        Known::Unknown => {
            append(
                file,
                &entry(&resolved.name, key, resolved.hash.then_some(salt)),
            )?;
            super::diagnostics::record("tunnel.hostkey", "Trusted the server's SSH host key");
        }
        Known::Changed(_) | Known::Revoked(_) => {
            return Err(format!("{}: This computer already has a different SSH host key for {}. PandaCode will not replace it.", super::tunnel::HOST_KEY_CHANGED, resolved.name));
        }
    }
    Ok(
        json!({ "host": resolved.name, "keyType": key.label(), "fingerprint": key.fingerprint(), "knownHostsFile": display(file) }),
    )
}

/// Why the saved keys of `resolved` cannot be replaced from the app, if they cannot: an entry in a
/// system-wide file (not this user's to edit) or a wildcard entry (it names other hosts too).
fn replace_blocker(resolved: &Resolved, key: &HostKey) -> Option<String> {
    let global = check_files(&resolved.global_files, &resolved.name, std::slice::from_ref(key));
    if let Known::Changed(lines) = global {
        return Some(format!(
            "The saved key is in a system-wide file ({}), which PandaCode doesn't edit. Ask the computer's administrator to remove that entry.",
            lines.join(", ")
        ));
    }
    for file in &resolved.user_files {
        let Ok(content) = std::fs::read_to_string(file) else { continue };
        if let Err(lines) = without_host(&content, &resolved.name) {
            let at: Vec<String> = lines.iter().map(|line| format!("{}:{line}", display(file))).collect();
            return Some(format!(
                "The saved key is in an entry that also covers other servers ({}), so PandaCode won't edit it. Remove it in that file, then choose Check again.",
                at.join(", ")
            ));
        }
    }
    None
}

/// `content` without the entries that name `name`, as `ssh-keygen -R` removes them: hashed entries
/// for it are dropped; in a plain entry the exact name is taken out of its host list (the line goes
/// when nothing else is left). `@revoked` and `@cert-authority` lines are kept. Returns the new
/// content and the 1-based numbers of the lines changed, or `Err` with the lines that name `name`
/// only through a wildcard (removing those would touch other hosts).
pub(crate) fn without_host(content: &str, name: &str) -> std::result::Result<(String, Vec<usize>), Vec<usize>> {
    let (mut out, mut changed, mut wild) = (String::new(), Vec::new(), Vec::new());
    for (index, raw) in content.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\n', '\r']);
        let ending = &raw[line.len()..];
        let trimmed = line.trim_start();
        let hosts = trimmed.split_whitespace().next().unwrap_or_default();
        if trimmed.is_empty() || trimmed.starts_with('#') || hosts.starts_with('@') || !hosts_match(hosts, name) {
            out.push_str(raw);
            continue;
        }
        changed.push(index + 1);
        if hosts.starts_with("|1|") {
            continue;
        }
        let mut kept = Vec::new();
        for pattern in hosts.split(',') {
            let plain = pattern.strip_prefix('!').unwrap_or(pattern);
            let hit = !pattern.starts_with('!') && glob(&plain.to_ascii_lowercase(), name);
            if hit && (plain.contains('*') || plain.contains('?')) {
                wild.push(index + 1);
            }
            if !hit {
                kept.push(pattern);
            }
        }
        if kept.iter().any(|pattern| !pattern.starts_with('!')) {
            out.push_str(&format!("{}{}{}", kept.join(","), &trimmed[hosts.len()..], ending));
        }
    }
    if wild.is_empty() {
        Ok((out, changed))
    } else {
        wild.dedup();
        Err(wild)
    }
}

/// Writes `content` to `path` through a temporary file in the same folder and a rename, keeping
/// the file's permissions, after saving the old content as `<path>.old`. A symlinked file is
/// written where the link points.
fn rewrite(path: &Path, old: &str, content: &str) -> Result<()> {
    use std::io::Write;
    let path = std::fs::canonicalize(path).map_err(|e| format!("Could not open {}: {e}", display(path)))?;
    let with = |suffix: &str| {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(suffix);
        path.with_file_name(name)
    };
    let write = |target: &Path, text: &str| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(target)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    };
    write(&with(".old"), old).map_err(|e| format!("Could not save a backup of {}: {e}", display(&path)))?;
    let temp = with(&format!(".pandacode-{}", uuid::Uuid::new_v4().simple()));
    let result = write(&temp, content)
        .and_then(|_| match std::fs::metadata(&path) {
            Ok(meta) => std::fs::set_permissions(&temp, meta.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|_| std::fs::rename(&temp, &path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.map_err(|e| format!("Could not write {}: {e}", display(&path)))
}

/// Re-checks every known_hosts file, removes the other keys saved for `resolved.name` from the
/// user files, then adds `key`. The scanned key revoked anywhere, an entry in a system-wide file,
/// or a wildcard entry stops it before anything is written.
pub(crate) fn replace(resolved: &Resolved, key: &HostKey, salt: &[u8]) -> Result<Value> {
    let files: Vec<PathBuf> = resolved.user_files.iter().chain(&resolved.global_files).cloned().collect();
    let removed = match check_files(&files, &resolved.name, std::slice::from_ref(key)) {
        Known::Revoked(_) => return Err(format!("{}: The key {} sends now is marked as revoked on this computer. PandaCode will not trust it.", super::tunnel::HOST_KEY_CHANGED, resolved.name)),
        Known::Matches | Known::Unknown => Vec::new(),
        Known::Changed(_) => {
            if let Some(why) = replace_blocker(resolved, key) {
                return Err(format!("{}: {why}", super::tunnel::HOST_KEY_CHANGED));
            }
            let mut removed = Vec::new();
            for file in &resolved.user_files {
                let Ok(content) = std::fs::read_to_string(file) else { continue };
                let (next, lines) = without_host(&content, &resolved.name).map_err(|_| format!("{}: The saved key changed while it was being replaced. Check the server's key again.", super::tunnel::HOST_KEY_CHANGED))?;
                if !lines.is_empty() {
                    rewrite(file, &content, &next)?;
                    removed.extend(lines.iter().map(|line| format!("{}:{line}", display(file))));
                }
            }
            super::diagnostics::record("tunnel.hostkey", "Removed the server's old SSH host key after the user confirmed the new one");
            removed
        }
    };
    let mut value = trust(resolved, key, salt)?;
    value["removed"] = json!(removed);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A syntactically valid blob for `kind` (its name, then `extra` as the key body).
    fn blob(kind: &str, extra: &[u8]) -> Vec<u8> {
        let mut blob = (kind.len() as u32).to_be_bytes().to_vec();
        blob.extend_from_slice(kind.as_bytes());
        blob.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        blob.extend_from_slice(extra);
        blob
    }
    fn key(kind: &str, extra: &[u8]) -> HostKey {
        HostKey {
            kind: kind.into(),
            blob: blob(kind, extra),
        }
    }
    fn line(host: &str, key: &HostKey) -> String {
        format!("{host} {} {}", key.kind, STANDARD.encode(&key.blob))
    }
    fn target() -> SshTarget {
        SshTarget {
            host: "box.example".into(),
            user: "panda".into(),
            port: 22,
            socket: None,
        }
    }
    fn temp_dir() -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pandacode-hk-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn resolved(dir: &Path, hash: bool) -> Resolved {
        Resolved {
            hostname: "box.example".into(),
            port: 2222,
            name: "[box.example]:2222".into(),
            user_files: vec![dir.join(".ssh/known_hosts")],
            global_files: vec![dir.join("global_known_hosts")],
            hash,
            proxy: None,
        }
    }

    #[test]
    fn keyscan_output_parses_to_validated_keys_preferring_ed25519() {
        let (ed, rsa, ecdsa) = (
            key("ssh-ed25519", &[7; 32]),
            key("ssh-rsa", &[1; 64]),
            key("ecdsa-sha2-nistp256", &[4; 65]),
        );
        let output = format!(
            "# box.example:22 SSH-2.0-OpenSSH_9.9\n{}\n{}\n\n{}\n{}\nbox.example ssh-ed25519 !!notbase64\nbox.example ssh-dss AAAA\n[box.example]:2222 ssh-ed25519 {}\n",
            line("box.example", &rsa), line("box.example", &ecdsa), line("box.example", &ed), line("box.example", &ed),
            STANDARD.encode(blob("ssh-rsa", &[9])),
        );
        let keys = parse_keyscan(&output);
        assert_eq!(
            keys,
            vec![rsa.clone(), ecdsa.clone(), ed.clone()],
            "duplicates, bad base64, unknown types and a blob naming another type are dropped"
        );
        assert_eq!(preferred(&keys), Some(&ed));
        assert_eq!(preferred(&[rsa.clone(), ecdsa.clone()]), Some(&ecdsa));
        assert_eq!(preferred(&[]), None);
        assert!(parse_keyscan("").is_empty());
    }

    #[test]
    fn fingerprints_match_ssh_keygen() {
        // `ssh-keygen -lf` prints this fingerprint for the same key.
        let encoded = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        let parsed = HostKey::parse("ssh-ed25519", encoded).unwrap();
        assert_eq!(
            parsed.fingerprint(),
            "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
        );
        assert_eq!(parsed.label(), "ED25519");
        assert_eq!(key("ssh-rsa", &[1]).label(), "RSA");
        assert_eq!(key("ecdsa-sha2-nistp384", &[1]).label(), "ECDSA");
    }

    #[test]
    fn known_names_follow_ssh() {
        assert_eq!(known_name("Box.Example", 22), "box.example");
        assert_eq!(known_name("box.example", 2222), "[box.example]:2222");
        assert_eq!(known_name("[2001:db8::1]", 22), "2001:db8::1");
        assert_eq!(known_name("2001:db8::1", 2200), "[2001:db8::1]:2200");
    }

    #[test]
    fn lookup_tells_unknown_matching_changed_and_revoked_apart() {
        let (ed, other) = (key("ssh-ed25519", &[7; 32]), key("ssh-ed25519", &[8; 32]));
        let keys = [ed.clone()];
        assert_eq!(lookup("", "kh", "box.example", &keys), Known::Unknown);
        assert_eq!(
            lookup(
                &line("elsewhere.example", &other),
                "kh",
                "box.example",
                &keys
            ),
            Known::Unknown
        );
        assert_eq!(
            lookup(&line("box.example", &ed), "kh", "box.example", &keys),
            Known::Matches
        );
        let changed = format!("# comment\n{}\n", line("box.example,10.0.0.5", &other));
        assert_eq!(
            lookup(&changed, "kh", "box.example", &keys),
            Known::Changed(vec!["kh:2".into()])
        );
        // Another type for the host counts as changed too: ssh refuses it under strict checking.
        assert_eq!(
            lookup(
                &line("box.example", &key("ssh-rsa", &[1; 8])),
                "kh",
                "box.example",
                &keys
            ),
            Known::Changed(vec!["kh:1".into()])
        );
        assert_eq!(
            lookup(
                &format!("@revoked {}", line("*", &ed)),
                "kh",
                "box.example",
                &keys
            ),
            Known::Revoked(vec!["kh:1".into()])
        );
        assert_eq!(
            lookup(
                &format!("@cert-authority {}", line("*.example", &other)),
                "kh",
                "box.example",
                &keys
            ),
            Known::Unknown
        );
        assert_eq!(
            lookup(
                &line("*.example,!box.example", &other),
                "kh",
                "box.example",
                &keys
            ),
            Known::Unknown,
            "a negated pattern excludes the line"
        );
        assert_eq!(
            lookup(&line("b?x.*", &other), "kh", "box.example", &keys),
            Known::Changed(vec!["kh:1".into()])
        );
        assert_eq!(
            lookup(
                &line("box.example", &other),
                "kh",
                "[box.example]:2222",
                &keys
            ),
            Known::Unknown,
            "another port is another host"
        );
        let hashed = entry("[box.example]:2222", &other, Some(&[5; 20]));
        assert!(hashed.starts_with("|1|"));
        assert_eq!(
            lookup(&hashed, "kh", "[box.example]:2222", &keys),
            Known::Changed(vec!["kh:1".into()]),
            "hashed entries are matched"
        );
        assert_eq!(lookup(&hashed, "kh", "box.example", &keys), Known::Unknown);
        assert_eq!(
            combine([
                Known::Unknown,
                Known::Changed(vec!["a:1".into()]),
                Known::Matches
            ]),
            Known::Matches
        );
        assert_eq!(
            combine([
                Known::Changed(vec!["a:1".into()]),
                Known::Changed(vec!["b:2".into()])
            ]),
            Known::Changed(vec!["a:1".into(), "b:2".into()])
        );
        assert_eq!(
            combine([Known::Matches, Known::Revoked(vec!["a:1".into()])]),
            Known::Revoked(vec!["a:1".into()])
        );
    }

    #[test]
    fn ssh_g_settings_resolve_the_name_files_and_hashing() {
        let home = Path::new("/home/me");
        let out = "user panda\nhostname 203.0.113.10\nport 2222\nuserknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2\nglobalknownhostsfile /etc/ssh/ssh_known_hosts\nhashknownhosts yes\n";
        let r = parse_ssh_g(out, &target(), home);
        assert_eq!(
            (r.hostname.as_str(), r.port, r.name.as_str(), r.hash),
            ("203.0.113.10", 2222, "[203.0.113.10]:2222", true)
        );
        assert_eq!(
            r.user_files,
            [
                home.join(".ssh/known_hosts"),
                home.join(".ssh/known_hosts2")
            ]
        );
        let alias = parse_ssh_g(
            "hostname box.example\nport 2222\nhostkeyalias MyBox\n",
            &target(),
            home,
        );
        assert_eq!(
            alias.name, "mybox",
            "a HostKeyAlias is stored without the port"
        );
        let empty = parse_ssh_g("", &target(), home);
        assert_eq!(
            (
                empty.hostname.as_str(),
                empty.port,
                empty.name.as_str(),
                empty.hash
            ),
            ("box.example", 22, "box.example", false)
        );
        assert_eq!(empty.user_files, [home.join(".ssh/known_hosts")]);
        assert_eq!(
            parse_ssh_g("hostname -oProxyCommand=x\n", &target(), home).hostname,
            "box.example",
            "an option-like host is never used"
        );
        assert_eq!(
            keyscan_argv(&empty),
            ["-T", "10", "-p", "22", "--", "box.example"]
        );
    }

    #[test]
    fn trusting_appends_once_and_keeps_existing_lines() {
        let dir = temp_dir();
        let r = resolved(&dir, false);
        let ed = key("ssh-ed25519", &[7; 32]);
        let file = r.user_files[0].clone();
        trust(&r, &ed, &[1; 20]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(file.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{}\n", line("[box.example]:2222", &ed))
        );
        trust(&r, &ed, &[1; 20]).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().lines().count(),
            1,
            "an already trusted key is not added again"
        );
        // A file without a final newline still gets the entry on its own line.
        std::fs::write(&file, "other.example ssh-ed25519 AAAA").unwrap();
        trust(&r, &ed, &[1; 20]).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            [
                "other.example ssh-ed25519 AAAA",
                line("[box.example]:2222", &ed).as_str()
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hashed_entries_are_written_when_ssh_hashes_known_hosts() {
        let dir = temp_dir();
        let r = resolved(&dir, true);
        let ed = key("ssh-ed25519", &[7; 32]);
        trust(&r, &ed, &[3; 20]).unwrap();
        let text = std::fs::read_to_string(&r.user_files[0]).unwrap();
        assert!(
            text.starts_with("|1|") && !text.contains("box.example"),
            "{text}"
        );
        assert_eq!(lookup(&text, "kh", &r.name, &[ed]), Known::Matches);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trust_never_adds_beside_a_changed_or_revoked_key() {
        let dir = temp_dir();
        let r = resolved(&dir, false);
        let (ed, old) = (key("ssh-ed25519", &[7; 32]), key("ssh-ed25519", &[8; 32]));
        append(&r.user_files[0], &line("[box.example]:2222", &old)).unwrap();
        let before = std::fs::read_to_string(&r.user_files[0]).unwrap();
        let error = trust(&r, &ed, &[1; 20]).unwrap_err();
        assert!(error.starts_with("host_key_changed: "), "{error}");
        assert_eq!(
            std::fs::read_to_string(&r.user_files[0]).unwrap(),
            before,
            "the file is untouched"
        );
        // A different key only in the global file is refused as well.
        let other = resolved(&temp_dir(), false);
        std::fs::write(
            &other.global_files[0],
            format!("{}\n", line("[box.example]:2222", &old)),
        )
        .unwrap();
        assert!(trust(&other, &ed, &[1; 20])
            .unwrap_err()
            .starts_with("host_key_changed"));
        assert!(!other.user_files[0].exists());
        std::fs::write(
            &other.global_files[0],
            format!("@revoked {}\n", line("*", &ed)),
        )
        .unwrap();
        assert!(
            trust(&other, &ed, &[1; 20]).is_err(),
            "a revoked key is refused"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn scans_are_trusted_once_by_id_and_only_ssh_endpoints_are_scanned() {
        let dir = temp_dir();
        remember(Scan {
            id: "scan-a".into(),
            resolved: resolved(&dir, false),
            key: key("ssh-ed25519", &[7; 32]),
            action: Action::Trust,
            at: Instant::now(),
        });
        assert!(take("scan-b", Action::Trust).is_none());
        assert!(take("scan-a", Action::Replace).is_none(), "a trust scan never replaces");
        assert!(take("scan-a", Action::Trust).is_some());
        assert!(take("scan-a", Action::Trust).is_none(), "a scan id works once");
        assert!(target_of(json!({"kind": "url", "url": "https://relay.example"})).is_err());
        assert!(target_of(
            json!({"kind": "ssh", "host": "-oProxyCommand=x", "user": "panda", "port": 22})
        )
        .is_err());
        assert!(target_of(
            json!({"kind": "ssh", "host": "box.example", "user": "panda", "port": 22})
        )
        .is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_proxy_in_the_ssh_config_stops_the_scan_with_a_clear_message() {
        let home = Path::new("/home/me");
        let jump = parse_ssh_g("hostname 10.0.0.5\nport 22\nproxyjump bastion.example\n", &target(), home);
        assert_eq!(jump.proxy, Some("ProxyJump"));
        let refusal = proxy_refusal(&jump).unwrap();
        assert!(refusal.contains("10.0.0.5") && refusal.contains("ProxyJump") && refusal.contains("panda-connect info"), "{refusal}");
        let command = parse_ssh_g("hostname box.example\nproxycommand nc -X 5 -x proxy:1080 %h %p\n", &target(), home);
        assert_eq!(command.proxy, Some("ProxyCommand"));
        assert!(proxy_refusal(&command).unwrap().contains("ProxyCommand"));
        // `ssh -G` prints `none` (or nothing) when no proxy is set: those are scanned.
        assert_eq!(parse_ssh_g("hostname box.example\nproxycommand none\nproxyjump none\n", &target(), home).proxy, None);
        assert_eq!(parse_ssh_g("hostname box.example\n", &target(), home).proxy, None);
        assert!(proxy_refusal(&parse_ssh_g("", &target(), home)).is_none());
    }

    #[test]
    fn without_host_removes_only_that_hosts_entries() {
        let (old, other) = (key("ssh-ed25519", &[8; 32]), key("ssh-ed25519", &[9; 32]));
        let name = "[box.example]:2222";
        let hashed = entry(name, &old, Some(&[5; 20]));
        let content = format!(
            "# saved\n{}\n{}\n{}\n{}\n@revoked {}\n{}\r\n",
            line("elsewhere.example", &other), line(&format!("{name},10.0.0.5"), &old), hashed,
            line("[BOX.example]:2222", &old), line(name, &other), line("10.0.0.5,!x", &other),
        );
        let (next, lines) = without_host(&content, name).unwrap();
        assert_eq!(lines, [3, 4, 5]);
        assert_eq!(
            next,
            format!(
                "# saved\n{}\n{}\n@revoked {}\n{}\r\n",
                line("elsewhere.example", &other), line("10.0.0.5", &old), line(name, &other), line("10.0.0.5,!x", &other),
            ),
            "other hosts on a shared line stay; @revoked stays; line endings stay"
        );
        assert_eq!(lookup(&next, "kh", name, std::slice::from_ref(&old)), Known::Unknown);
        assert_eq!(without_host(&line("*.example", &old), "box.example"), Err(vec![1]), "a wildcard entry is never edited");
        assert_eq!(without_host("", name), Ok((String::new(), vec![])));
        assert_eq!(without_host(&line("a,!box.example,box.example", &old), "box.example"), Ok((line("a,!box.example,box.example", &old), vec![])), "a negation excludes the line");
    }

    #[test]
    fn a_changed_key_is_replaced_only_in_user_files_with_a_backup() {
        let dir = temp_dir();
        let r = resolved(&dir, false);
        let (ed, old) = (key("ssh-ed25519", &[7; 32]), key("ssh-ed25519", &[8; 32]));
        let file = r.user_files[0].clone();
        let before = format!("{}\n{}\n", line("other.example", &old), line("[box.example]:2222", &old));
        append(&file, before.trim_end()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert_eq!(replace_blocker(&r, &ed), None);
        let done = replace(&r, &ed, &[1; 20]).unwrap();
        assert_eq!(done["removed"], json!([format!("{}:2", display(&file))]));
        assert_eq!(done["fingerprint"], json!(ed.fingerprint()));
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, format!("{}\n{}\n", line("other.example", &old), line("[box.example]:2222", &ed)));
        let mut backup = file.clone().into_os_string();
        backup.push(".old");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), before, "the previous file is kept as known_hosts.old");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644, "the file keeps its permissions");
            assert_eq!(std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(check_files(&r.user_files, &r.name, std::slice::from_ref(&ed)), Known::Matches);
        // Replacing again changes nothing: the key is already the saved one.
        assert_eq!(replace(&r, &ed, &[1; 20]).unwrap()["removed"], json!([]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replacing_refuses_revoked_global_and_wildcard_entries_and_writes_nothing() {
        let (ed, old) = (key("ssh-ed25519", &[7; 32]), key("ssh-ed25519", &[8; 32]));
        // A system-wide entry.
        let dir = temp_dir();
        let r = resolved(&dir, false);
        std::fs::write(&r.global_files[0], format!("{}\n", line("[box.example]:2222", &old))).unwrap();
        let blocker = replace_blocker(&r, &ed).unwrap();
        assert!(blocker.contains("system-wide") && blocker.contains("global_known_hosts:1"), "{blocker}");
        assert!(replace(&r, &ed, &[1; 20]).unwrap_err().starts_with("host_key_changed: "));
        assert!(!r.user_files[0].exists(), "nothing written");
        let _ = std::fs::remove_dir_all(dir);
        // A wildcard entry in the user's file.
        let dir = temp_dir();
        let r = resolved(&dir, false);
        append(&r.user_files[0], &line("[box.example]:*", &old)).unwrap();
        let before = std::fs::read_to_string(&r.user_files[0]).unwrap();
        assert!(replace_blocker(&r, &ed).unwrap().contains("other servers"));
        assert!(replace(&r, &ed, &[1; 20]).is_err());
        assert_eq!(std::fs::read_to_string(&r.user_files[0]).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
        // The new key revoked.
        let dir = temp_dir();
        let r = resolved(&dir, false);
        append(&r.user_files[0], &line("[box.example]:2222", &old)).unwrap();
        std::fs::write(&r.global_files[0], format!("@revoked {}\n", line("*", &ed))).unwrap();
        let before = std::fs::read_to_string(&r.user_files[0]).unwrap();
        assert!(replace(&r, &ed, &[1; 20]).unwrap_err().contains("revoked"));
        assert_eq!(std::fs::read_to_string(&r.user_files[0]).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_typed_fingerprint_must_be_the_end_of_the_scanned_key() {
        let fp = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";
        for ok in ["vHdkr4UvCOqU", "r4UvCOqU", fp, "SHA256: +DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU", " r4Uv COqU "] {
            assert!(typed_matches(fp, ok).is_ok(), "{ok}");
        }
        for bad in ["", "4UvCOqU", "r4uvcoqu", "r4UvCOqX", "SHA256:", "+DiY3wvvV6Tu"] {
            let error = typed_matches(fp, bad).unwrap_err();
            assert!(error.starts_with("host_key_mismatch: "), "{bad}: {error}");
        }
    }

    #[tokio::test]
    async fn replacing_needs_a_changed_scan_and_the_fingerprint_the_user_typed() {
        let dir = temp_dir();
        // Its own host name: scans are remembered per name in one list other tests share.
        let r = Resolved { name: "[replace.example]:2222".into(), ..resolved(&dir, false) };
        let (ed, old) = (key("ssh-ed25519", &[7; 32]), key("ssh-ed25519", &[8; 32]));
        append(&r.user_files[0], &line("[replace.example]:2222", &old)).unwrap();
        let before = std::fs::read_to_string(&r.user_files[0]).unwrap();
        let scan = |id: &str, action| Scan { id: id.into(), resolved: r.clone(), key: ed.clone(), action, at: Instant::now() };
        let tail = |fp: String| fp[fp.len() - MIN_TYPED_FINGERPRINT..].to_owned();
        remember(scan("trust-only", Action::Trust));
        assert!(remote_relay_host_key_replace("trust-only".into(), ed.fingerprint()).await.is_err(), "an unknown-key scan cannot replace");
        remember(scan("wrong-fp", Action::Replace));
        let error = remote_relay_host_key_replace("wrong-fp".into(), tail(old.fingerprint())).await.unwrap_err();
        assert!(error.starts_with("host_key_mismatch: That is not the end of the key the server sent"), "{error}");
        let short = remote_relay_host_key_replace("wrong-fp".into(), tail(ed.fingerprint())[1..].to_owned()).await.unwrap_err();
        assert!(short.contains("at least the last 8 characters"), "{short}");
        assert_eq!(std::fs::read_to_string(&r.user_files[0]).unwrap(), before, "nothing written without the typed fingerprint");
        // A mistyped fingerprint leaves the scan to type again; the right end then replaces.
        remote_relay_host_key_replace("wrong-fp".into(), format!("  {} ", tail(ed.fingerprint()))).await.unwrap();
        assert_eq!(std::fs::read_to_string(&r.user_files[0]).unwrap(), format!("{}\n", line("[replace.example]:2222", &ed)));
        assert!(remote_relay_host_key_replace("wrong-fp".into(), ed.fingerprint()).await.is_err(), "the scan is used up");
        std::fs::write(&r.user_files[0], &before).unwrap();
        remember(scan("replace-ok", Action::Replace));
        assert!(remote_relay_host_key_trust("replace-ok".into()).await.is_err(), "Trust never takes a changed-key scan");
        remember(scan("replace-ok", Action::Replace));
        remote_relay_host_key_replace("replace-ok".into(), ed.fingerprint()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&r.user_files[0]).unwrap(), format!("{}\n", line("[replace.example]:2222", &ed)));
        let _ = std::fs::remove_dir_all(dir);
    }
}
