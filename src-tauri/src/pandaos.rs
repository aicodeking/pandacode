//! Settings → Connections → PandaOS: saved install/connect targets and two safe probes.
//! Only non-secret values live in `pandaos.json`; boat API keys go through `cloud_connect`
//! into the OS keychain and passwords or SSH keys are never accepted here.
//! The SSH probe is a plain TCP connect that reads the server's identification line; it never
//! runs `ssh` or passes any user value to a command. The boat probe only ever requests
//! `<scheme>://<host>[:port]/healthz` and never follows redirects.
use crate::Result;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
    net::{SocketAddr, ToSocketAddrs},
    sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncReadExt;

#[path = "pandaos_validate.rs"]
mod validate;
/// The SSH target rules, shared with the PandaOS relay tunnel (`remote/tunnel.rs`).
pub(crate) use validate::{validate_host, validate_port, validate_ssh_user};
#[path = "pandaos_consent.rs"]
mod consent;
pub(crate) use consent::{claude_install_settings, ensure_prompting_launch, install_target, InstallTarget, Ledger as InstallLedger, INSTALL_DATA};
#[cfg(test)]
pub(crate) use consent::Refusal;
pub(crate) use validate::{
    lock_file, parse_boat_url, probe_address_refused, validate_https_boat_url, validate_probe_addrs,
    validate_probe_literal, WriteLock, PROBE_ADDRESS_ERROR,
};
#[cfg(test)]
pub(crate) use validate::FORCE_DOT_LOCK;
use validate::*;

const FILE_NAME: &str = "pandaos.json";
/// Sibling advisory lock file: held across read → change → write → rename, so two PandaCode
/// instances never interleave a save (`replace_unchanged` stays as a second check).
const LOCK_FILE_NAME: &str = "pandaos.lock";
/// A hand-edited huge value is never echoed back whole in the load error.
const MAX_PARSE_ERROR_CHARS: usize = 300;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_TARGETS: usize = 50;
/// A `pandaos.*.tmp` left by a crashed save is removed once it is this old.
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);
/// RFC 4253 §4.2 lets servers send other lines before `SSH-2.0-…`; this bounds how much is read.
const MAX_BANNER_BYTES: usize = 1024;
const MAX_BANNER_CHARS: usize = 120;
const DEFAULT_SSH_PORT: u16 = 22;
const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const SSH_READ_TIMEOUT: Duration = Duration::from_secs(2);
const BOAT_TIMEOUT: Duration = Duration::from_secs(5);
/// The current `pandaos.json` format; a newer file is refused instead of being rewritten without its new fields.
pub const SCHEMA_VERSION: u32 = 1;
/// Timestamps go to the settings as JS numbers, which are exact only up to 2^53 - 1.
const MAX_SAFE_JS_INT: u64 = 9_007_199_254_740_991;
/// How long a load or save waits for another PandaCode window's `pandaos.lock` before giving up.
const LOCK_TIMEOUT: Duration = Duration::from_secs(3);
const LOCK_POLL: Duration = Duration::from_millis(15);
const LOCK_TIMEOUT_ERROR: &str = "Timed out waiting for the PandaOS settings lock; another PandaCode window may be saving.";
/// Probes open network connections; at most this many run at once.
const MAX_CONCURRENT_PROBES: usize = 4;
const PROBE_WAIT: Duration = Duration::from_secs(2);
const PROBE_BUSY_ERROR: &str = "Too many PandaOS connection probes are running; try again.";
static PROBE_SEMAPHORE: LazyLock<Arc<tokio::sync::Semaphore>> = LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PROBES)));
/// A probe's slot, shared with any lookup thread it starts; the slot frees only when every share is gone.
type ProbePermit = Arc<tokio::sync::OwnedSemaphorePermit>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub id: String,
    /// Optional fields default when missing, so a file written before a field existed still loads
    /// (and is then re-validated like any other); `deny_unknown_fields` still refuses extra keys.
    #[serde(default)]
    pub name: String,
    pub mode: String,
    pub profile: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_install_method")]
    pub install_method: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub acme_email: String,
    #[serde(default)]
    pub untrusted_tenants: bool,
    #[serde(default)]
    pub connect_panda_code: bool,
    #[serde(default)]
    pub connect_t3_code: bool,
    #[serde(default)]
    pub t3_direct: bool,
    /// The server runs its own PandaCode relay (`services.pandacode-host.relay = "self"`).
    #[serde(default)]
    pub own_relay: bool,
    #[serde(default)]
    pub agent_clis: Vec<String>,
    #[serde(default)]
    pub boat_api_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remote_device_id: String,
    #[serde(default)]
    pub checked_steps: Vec<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

fn default_ssh_port() -> u16 { DEFAULT_SSH_PORT }
fn default_install_method() -> String { "kexec".into() }
fn default_schema_version() -> u32 { SCHEMA_VERSION }

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TargetInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub mode: String,
    pub profile: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub ssh_user: String,
    #[serde(default = "default_ssh_port")]
    pub ssh_port: u16,
    #[serde(default = "default_install_method")]
    pub install_method: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub acme_email: String,
    #[serde(default)]
    pub untrusted_tenants: bool,
    #[serde(default)]
    pub connect_panda_code: bool,
    #[serde(default)]
    pub connect_t3_code: bool,
    #[serde(default)]
    pub t3_direct: bool,
    /// The server runs its own PandaCode relay (`services.pandacode-host.relay = "self"`).
    #[serde(default)]
    pub own_relay: bool,
    #[serde(default)]
    pub agent_clis: Vec<String>,
    #[serde(default)]
    pub boat_api_url: String,
    #[serde(default)]
    pub remote_device_id: String,
    #[serde(default)]
    pub checked_steps: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub targets: Vec<Target>,
    pub ssh_installed: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub snapshot: Snapshot,
    pub saved: Target,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshProbe {
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub banner: Option<String>,
    pub ssh_installed: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoatProbe {
    pub reachable: bool,
    pub status_code: Option<u16>,
    pub latency_ms: Option<u64>,
    pub health_url: String,
    pub error: Option<String>,
}

/// The on-disk shape of `pandaos.json`.
/// A file without `schemaVersion` predates it and is version 1.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stored {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    targets: Vec<Target>,
}

/// `state` keeps the real load error, so the settings can show it and Retry can re-read the file.
/// `disk` holds the bytes last read from or written to `path` (`None`: no file), so a change made
/// outside this process (a hand edit, a second instance) is noticed before it could be overwritten.
#[derive(Debug)]
struct Store {
    path: PathBuf,
    state: std::result::Result<Vec<Target>, String>,
    disk: Option<Vec<u8>>,
    /// `LOCK_TIMEOUT`; tests shorten it.
    lock_timeout: Duration,
}

impl Store {
    fn open(path: PathBuf) -> Self {
        let mut store = Store { path, state: Err(STORE_UNINITIALIZED.into()), disk: None, lock_timeout: LOCK_TIMEOUT };
        let _ = refresh(&mut store);
        store
    }
}

const STORE_UNINITIALIZED: &str = "PandaOS targets could not be loaded. Check pandaos.json in the PandaCode data folder.";

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

// --- Persistence ---

/// The raw file, at most `MAX_FILE_BYTES`; `None` when there is no file. Never writes.
/// Only a regular file is read: a symlink, directory or FIFO (which could block forever under the
/// store lock) is refused, both before opening and again on the opened handle.
fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => return Err(NOT_REGULAR.into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not open PandaOS targets: {error}")),
    }
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Could not open PandaOS targets: {error}")),
    };
    if !file.metadata().is_ok_and(|meta| is_plain_file(&meta)) {
        return Err(NOT_REGULAR.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("Could not read PandaOS targets: {e}"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("The PandaOS targets file is too large.".into());
    }
    Ok(Some(bytes))
}

const NOT_REGULAR: &str = "The PandaOS targets file is not a regular file (a link, folder or pipe); replace pandaos.json with a plain file.";
const NOT_PLAIN_FILE: &str = "is a link, junction or folder, not a plain file";

/// On Windows `pandaos.json` lives under `%APPDATA%` (user-profile ACL) and holds only non-secret
/// settings. `FILE_FLAG_OPEN_REPARSE_POINT` opens a symlink or junction itself instead of its
/// target, and the handle's attributes are then checked, closing the swap-in race like Unix
/// `O_NOFOLLOW` without extra native crates.
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

#[cfg(windows)]
fn windows_no_follow(options: &mut std::fs::OpenOptions) {
    use std::os::windows::fs::OpenOptionsExt;
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
}

/// A regular file and (on Windows) not a reparse point: checked on the opened handle, race-free.
pub(crate) fn is_plain_file(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    meta.is_file()
}

/// Refuses a handle that is not a plain file (see `is_plain_file`).
fn ensure_plain_file(file: std::fs::File) -> std::io::Result<std::fs::File> {
    if is_plain_file(&file.metadata()?) {
        Ok(file)
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, NOT_PLAIN_FILE))
    }
}

/// Never follows a symlink swapped in after the check, and never blocks on a FIFO (`O_NONBLOCK`).
pub(crate) fn open_regular(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    windows_no_follow(&mut options);
    options.open(path)
}

/// Parses and re-validates `pandaos.json`; a missing file is an empty list.
fn parse_file(bytes: Option<&[u8]>) -> Result<Vec<Target>> {
    let Some(bytes) = bytes else { return Ok(Vec::new()) };
    let stored: Stored = serde_json::from_slice(bytes).map_err(|e| format!("Could not load PandaOS targets: {FILE_NAME} is not valid ({}).", cap_chars(&e.to_string(), MAX_PARSE_ERROR_CHARS)))?;
    if stored.schema_version == 0 || stored.schema_version > SCHEMA_VERSION {
        return Err(format!("Could not load PandaOS targets: {FILE_NAME} uses schema version {} which this version of PandaCode does not support.", stored.schema_version));
    }
    revalidate(stored.targets)
}
/// At most `max` Unicode scalar values (never splits a character), with `…` when cut.
fn cap_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Hand-edited files pass through the same checks as saves, so a stored `-oProxyCommand` host never loads.
fn revalidate(targets: Vec<Target>) -> Result<Vec<Target>> {
    if targets.len() > MAX_TARGETS {
        return Err(format!("The PandaOS targets file lists more than {MAX_TARGETS} targets."));
    }
    targets.into_iter().enumerate().try_fold(Vec::new(), |checked: Vec<Target>, (index, target)| {
        let target = revalidate_one(target).map_err(|e| format!("PandaOS target {} in {FILE_NAME} is not valid: {e}", index + 1))?;
        if checked.iter().any(|t| t.id == target.id) {
            return Err(format!("PandaOS target {} in {FILE_NAME} repeats the id of another target.", index + 1));
        }
        Ok(checked.into_iter().chain(std::iter::once(target)).collect())
    })
}

fn revalidate_one(target: Target) -> Result<Target> {
    let Target { id, name, mode, profile, host, ssh_user, ssh_port, install_method, domain, acme_email, untrusted_tenants, connect_panda_code, connect_t3_code, t3_direct, own_relay, agent_clis, boat_api_url, remote_device_id, checked_steps, created_at, updated_at } = target;
    let id = validate_id(&id)?;
    let input = TargetInput { id: None, name, mode, profile, host, ssh_user, ssh_port, install_method, domain, acme_email, untrusted_tenants, connect_panda_code, connect_t3_code, t3_direct, own_relay, agent_clis, boat_api_url, remote_device_id, checked_steps };
    validated_in_range(input, id, created_at, updated_at)
}

/// `validated` plus the JS-safe timestamp range, so neither a load nor a save yields a target the settings cannot read back.
fn validated_in_range(input: TargetInput, id: String, created_at: u64, updated_at: u64) -> Result<Target> {
    if created_at > MAX_SAFE_JS_INT || updated_at > MAX_SAFE_JS_INT {
        return Err("Timestamp is out of range.".into());
    }
    validated(input, id, created_at, updated_at)
}

/// Writes the whole list through a fresh private (0600) temp file and a rename, so a crash never
/// leaves half a file and other local users cannot read it. `create_new` (O_CREAT|O_EXCL) never
/// follows a planted symlink, and the unique name never collides with another writer. `expected` is
/// the file as last validated; if it changed since, the temp file is dropped and nothing is replaced.
fn persist(path: &Path, targets: &[Target], expected: Option<&[u8]>) -> Result<Vec<u8>> {
    let stored = Stored { schema_version: SCHEMA_VERSION, targets: targets.to_vec() };
    let bytes = serde_json::to_vec_pretty(&stored).map_err(|e| e.to_string())?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let temp = dir.join(format!("pandaos.{}.tmp", uuid::Uuid::new_v4()));
    sweep_stale_temps(dir, &temp);
    let written = write_private(&temp, &bytes).map_err(|e| format!("Could not save PandaOS targets: {e}"));
    if let Err(error) = written.and_then(|()| replace_unchanged(&temp, path, expected)) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    sync_dir(dir);
    Ok(bytes)
}

/// Removes `pandaos.*.tmp` files a crashed save left behind, once older than `STALE_TEMP_AGE`.
/// Best effort: I/O errors are ignored, `current` is never touched and only regular files go.
fn sweep_stale_temps(dir: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.filter_map(std::result::Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("pandaos.") || !name.ends_with(".tmp") || current.file_name() == Some(entry.file_name().as_os_str()) {
            continue;
        }
        let stale = entry.metadata().ok().filter(|meta| meta.file_type().is_file()).and_then(|meta| meta.modified().ok()).and_then(|modified| now.duration_since(modified).ok()).is_some_and(|age| age > STALE_TEMP_AGE);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Re-reads `path` right before the rename, narrowing the window in which another process's edit is lost.
fn replace_unchanged(temp: &Path, path: &Path, expected: Option<&[u8]>) -> Result<()> {
    if read_file(path)?.as_deref() != expected {
        return Err("PandaOS targets were changed outside PandaCode; retry your change.".into());
    }
    std::fs::rename(temp, path).map_err(|e| format!("Could not save PandaOS targets: {e}"))
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    windows_no_follow(&mut options);
    let mut file = ensure_plain_file(options.open(path)?)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Makes the rename durable. The new file is already in place, so a failure here is logged, not
/// reported as a failed save (some file systems cannot sync a directory).
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(error) = std::fs::File::open(dir).and_then(|d| d.sync_all()) {
        eprintln!("pandaos: could not sync {}: {error}", dir.display());
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Opens (creating, 0600, never through a symlink) `pandaos.lock` next to `path`.
fn open_lock_file(path: &Path) -> Result<std::fs::File> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    validate::open_lock_file(&dir.join(LOCK_FILE_NAME))
}

/// The locked `pandaos.lock` next to `path`, never degrading; dropping the handle unlocks.
#[cfg(test)]
fn lock_dir(path: &Path, exclusive: bool) -> Result<std::fs::File> {
    let file = open_lock_file(path)?;
    acquire_lock_or_unsupported(poll_lock(&file, exclusive, LOCK_TIMEOUT), false).map(|_| file)
}

/// Hold an exclusive advisory lock, or a dot-lock where advisory locks are unsupported.
fn lock_for_write(store: &Store) -> Result<Option<WriteLock>> {
    let dir = store.path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    lock_file(&dir.join(LOCK_FILE_NAME), &store.path, store.lock_timeout).map(Some)
}

/// The list as it is on disk now, read under a shared lock so a concurrent save is never seen half
/// done. A data folder where the lock file cannot be created, or whose file system cannot lock, is
/// still read (the rename is atomic), but a lock held elsewhere past the timeout is reported instead
/// of waited on forever. Saves and deletes take the exclusive lock the same way (`lock_for_write`).
fn load_in(store: &mut Store) -> Result<Vec<Target>> {
    let _lock = match open_lock_file(&store.path) {
        Ok(file) => acquire_lock_or_unsupported(poll_lock(&file, false, store.lock_timeout), true)?.then_some(file),
        Err(_) => None,
    };
    refresh(store)
}

/// Always initializes the store; a load error is kept for the settings and also returned for the log.
pub fn setup(dir: &Path) -> Result<()> {
    let store = Store::open(dir.join(FILE_NAME));
    let outcome = store.state.as_ref().map(|_| ()).map_err(Clone::clone);
    STORE.set(Mutex::new(store)).map_err(|_| "PandaOS targets are already initialized.".to_owned())?;
    outcome
}

fn store() -> Result<MutexGuard<'static, Store>> {
    lock_store(&STORE)
}

/// A panic while holding the lock cannot leave the list half-updated (it is replaced whole), so poison is ignored.
fn lock_store(cell: &'static OnceLock<Mutex<Store>>) -> Result<MutexGuard<'static, Store>> {
    Ok(cell.get().ok_or(STORE_UNINITIALIZED)?.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The list as it is on disk now: a damaged list or a file changed outside this process (hand edit,
/// second instance) is read again, so fixing the file needs no restart and an outside change is
/// never silently overwritten. An unreadable file keeps its error and is left untouched.
fn refresh(store: &mut Store) -> Result<Vec<Target>> {
    match read_file(&store.path) {
        Ok(bytes) if store.state.is_ok() && bytes == store.disk => {}
        Ok(bytes) => {
            store.state = parse_file(bytes.as_deref());
            store.disk = bytes;
        }
        Err(error) => store.state = Err(error),
    }
    store.state.clone()
}

/// Writes `next` and remembers its bytes, so only later outside changes count as external edits.
fn commit(store: &mut Store, next: Vec<Target>) -> Result<Snapshot> {
    store.disk = Some(persist(&store.path, &next, store.disk.as_deref())?);
    let snapshot = snapshot_of(&next);
    store.state = Ok(next);
    Ok(snapshot)
}

/// Refuses while the file is damaged, so a bad `pandaos.json` is never silently overwritten.
fn save_in(store: &mut Store, input: TargetInput, now: u64) -> Result<SaveResult> {
    let _lock = lock_for_write(store)?;
    let (next, saved) = upsert(&refresh(store)?, input, now)?;
    Ok(SaveResult { snapshot: commit(store, next)?, saved })
}

fn delete_in(store: &mut Store, id: &str) -> Result<Snapshot> {
    let _lock = lock_for_write(store)?;
    let next = remove(&refresh(store)?, id)?;
    commit(store, next)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn snapshot_of(targets: &[Target]) -> Snapshot { Snapshot { targets: targets.to_vec(), ssh_installed: ssh_installed() } }

/// The list with `input` added or updated; never changes `targets` itself.
fn upsert(targets: &[Target], input: TargetInput, now: u64) -> Result<(Vec<Target>, Target)> {
    let existing = match input.id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => {
            validate_id(id)?;
            Some(targets.iter().find(|t| t.id == id).ok_or("This PandaOS target no longer exists.")?)
        }
        None => None,
    };
    if existing.is_none() && targets.len() >= MAX_TARGETS {
        return Err(format!("Use up to {MAX_TARGETS} PandaOS targets."));
    }
    let id = existing.map_or_else(|| uuid::Uuid::new_v4().to_string(), |t| t.id.clone());
    let created_at = existing.map_or(now, |t| t.created_at).min(MAX_SAFE_JS_INT);
    let updated_at = existing.map_or(now, |t| now.max(t.updated_at.saturating_add(1))).min(MAX_SAFE_JS_INT);
    let saved = validated_in_range(input, id, created_at, updated_at)?;
    let next = match existing {
        Some(_) => targets.iter().map(|t| if t.id == saved.id { saved.clone() } else { t.clone() }).collect(),
        None => targets.iter().cloned().chain(std::iter::once(saved.clone())).collect(),
    };
    Ok((next, saved))
}

/// The list without `id`; never changes `targets` itself.
fn remove(targets: &[Target], id: &str) -> Result<Vec<Target>> {
    if !targets.iter().any(|t| t.id == id) {
        return Err("This PandaOS target no longer exists.".into());
    }
    Ok(targets.iter().filter(|t| t.id != id).cloned().collect())
}

/// `<scheme>://<host>[:port]/healthz`: the path of the saved address is dropped.
fn health_url(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{}://{host}:{port}/healthz", url.scheme()),
        None => format!("{}://{host}/healthz", url.scheme()),
    }
}

// --- Probes ---

/// Whether an `ssh` client is installed; GUI launches miss shell PATHs, so common prefixes count too.
fn ssh_installed() -> bool {
    let name = if cfg!(windows) { "ssh.exe" } else { "ssh" };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    if cfg!(windows) {
        dirs.push(PathBuf::from(r"C:\Windows\System32\OpenSSH"));
    } else {
        dirs.extend(["/usr/bin", "/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    dirs.into_iter().any(|dir| dir.join(name).is_file())
}

/// Printable ASCII from one line, at most 120 characters.
fn clean_line(line: &[u8]) -> Option<String> {
    let clean: String = line.iter().filter(|b| (0x20..=0x7e).contains(*b)).map(|b| char::from(*b)).take(MAX_BANNER_CHARS).collect();
    Some(clean.trim().to_owned()).filter(|s| !s.is_empty())
}

/// The first `SSH-` line (RFC 4253 §4.2 allows preamble lines before it); other services' text is never returned.
fn sanitize_banner(bytes: &[u8]) -> Option<String> {
    bytes.split(|b| *b == b'\n').filter_map(clean_line).find(|line| line.starts_with("SSH-"))
}

/// Whether `bytes` holds a complete (newline-terminated) line that starts with `SSH-`.
fn has_ssh_line(bytes: &[u8]) -> bool {
    let complete = bytes.iter().filter(|b| **b == b'\n').count();
    bytes.split(|b| *b == b'\n').take(complete).filter_map(clean_line).any(|line| line.starts_with("SSH-"))
}

fn elapsed_ms(start: Instant) -> u64 { u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX) }

fn unreachable_ssh(error: String) -> SshProbe {
    SshProbe { reachable: false, latency_ms: None, banner: None, ssh_installed: ssh_installed(), error: Some(error) }
}

/// Reads until a complete `SSH-` line, 1024 bytes, end of stream or the read timeout, whichever comes first.
async fn read_banner(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    let mut buffer = vec![0_u8; MAX_BANNER_BYTES];
    let mut filled = 0;
    let deadline = tokio::time::Instant::now() + SSH_READ_TIMEOUT;
    while filled < MAX_BANNER_BYTES && !has_ssh_line(&buffer[..filled]) {
        match tokio::time::timeout_at(deadline, stream.read(&mut buffer[filled..])).await {
            Ok(Ok(n)) if n > 0 => filled += n,
            _ => break,
        }
    }
    buffer.truncate(filled);
    buffer
}

async fn probe_ssh_inner(host: &str, port: u16, permit: &ProbePermit) -> Result<SshProbe> {
    let host = validate_host(host)?;
    if host.is_empty() {
        return Err("Enter the host to check.".into());
    }
    validate_port(port)?;
    let bare = host.trim_start_matches('[').trim_end_matches(']').to_owned();
    if validate_ssh_probe_literal(&bare).is_err() {
        return Ok(unreachable_ssh(SSH_PROBE_ADDRESS_ERROR.into()));
    }
    let start = Instant::now();
    let deadline = tokio::time::Instant::now() + SSH_CONNECT_TIMEOUT;
    let addrs: Vec<SocketAddr> = match tokio::time::timeout_at(deadline, spawn_lookup(permit, move || resolve_blocking(&bare, port))).await {
        Err(_) => return Ok(unreachable_ssh(format!("Looking up {host} took longer than {} seconds.", SSH_CONNECT_TIMEOUT.as_secs()))),
        Ok(Err(_) | Ok(Err(_))) => return Ok(unreachable_ssh(format!("Could not find {host}. Check the host name."))),
        Ok(Ok(Ok(addrs))) => addrs,
    };
    if addrs.is_empty() {
        return Ok(unreachable_ssh(format!("Could not find {host}. Check the host name.")));
    }
    let Ok(addrs) = validate_ssh_probe_addrs(addrs) else {
        return Ok(unreachable_ssh(SSH_PROBE_ADDRESS_ERROR.into()));
    };
    let mut stream = match tokio::time::timeout_at(deadline, tokio::net::TcpStream::connect(addrs.as_slice())).await {
        Err(_) => return Ok(unreachable_ssh(format!("{host}:{port} did not answer within {} seconds.", SSH_CONNECT_TIMEOUT.as_secs()))),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            return Ok(unreachable_ssh(format!("{host}:{port} refused the connection. Is SSH running on that port?")));
        }
        Ok(Err(_)) => return Ok(unreachable_ssh(format!("Could not connect to {host}:{port}. Check the address and your network."))),
        Ok(Ok(stream)) => stream,
    };
    let latency_ms = elapsed_ms(start);
    let bytes = read_banner(&mut stream).await;
    let banner = sanitize_banner(&bytes);
    let error = match &banner {
        Some(_) => None,
        None if bytes.split(|b| *b == b'\n').any(|line| clean_line(line).is_some()) => Some("The port answered, but not with an SSH greeting.".to_owned()),
        None => Some("The port is open but sent no SSH greeting.".to_owned()),
    };
    Ok(SshProbe { reachable: true, latency_ms: Some(latency_ms), banner, ssh_installed: ssh_installed(), error })
}

fn boat_status_error(status: reqwest::StatusCode) -> Option<String> {
    let code = status.as_u16();
    // Strict 200 OK, matching the POSIX and Windows walkthrough `/healthz` checks.
    if status == reqwest::StatusCode::OK {
        None
    } else if status.is_redirection() {
        Some(format!("The boat API answered with a redirect (HTTP {code}); PandaCode does not follow redirects. Use the final https:// address."))
    } else if status.is_success() {
        Some(format!("The boat API health check answered HTTP {code} (expected 200 OK)."))
    } else {
        Some(format!("The boat API health check answered HTTP {code}."))
    }
}

async fn probe_boat_inner(api_url: &str, permit: &ProbePermit) -> Result<BoatProbe> {
    probe_boat_with(api_url, permit, reqwest::Client::builder()).await
}

/// `probe_boat_inner` on a given client builder (tests pass one with a proxy to prove it is cleared).
async fn probe_boat_with(api_url: &str, permit: &ProbePermit, base: reqwest::ClientBuilder) -> Result<BoatProbe> {
    let url = parse_boat_url(api_url)?;
    let health_url = health_url(&url);
    // The connector skips DNS for IP literals.
    if let Err(error) = validate_probe_literal(&url) {
        return Ok(BoatProbe { reachable: false, status_code: None, latency_ms: None, health_url, error: Some(error.to_string()) });
    }
    let lookup_permit = Arc::clone(permit);
    let client = crate::cloud::http::boat_client_with_lookup(&url, BOAT_TIMEOUT, base, move |host| {
        let lookup = spawn_lookup(&lookup_permit, move || resolve_blocking(&host, 0));
        async move { lookup.await.map_err(std::io::Error::other)? }
    })?;
    let start = Instant::now();
    match client.get(&health_url).send().await {
        Ok(response) => {
            let status = response.status();
            Ok(BoatProbe { reachable: status == reqwest::StatusCode::OK, status_code: Some(status.as_u16()), latency_ms: Some(elapsed_ms(start)), error: boat_status_error(status), health_url })
        }
        Err(error) => {
            let message = if probe_address_refused(&error) {
                PROBE_ADDRESS_ERROR.into()
            } else if error.is_timeout() {
                format!("The boat API did not answer within {} seconds.", BOAT_TIMEOUT.as_secs())
            } else if error.is_connect() {
                "Could not reach the boat API. Check the address and your network.".to_owned()
            } else {
                "The boat API health check failed.".to_owned()
            };
            Ok(BoatProbe { reachable: false, status_code: None, latency_ms: None, health_url, error: Some(message) })
        }
    }
}

/// A permit from `semaphore` within `wait`, or the throttle error; held for the whole probe.
async fn probe_permit(semaphore: &Arc<tokio::sync::Semaphore>, wait: Duration) -> Result<ProbePermit> {
    match tokio::time::timeout(wait, Arc::clone(semaphore).acquire_owned()).await {
        Ok(Ok(permit)) => Ok(Arc::new(permit)),
        Ok(Err(_)) | Err(_) => Err(PROBE_BUSY_ERROR.into()),
    }
}

/// Runs a blocking lookup on its own thread, which keeps a share of `permit` until the lookup returns:
/// a timeout abandons the task, not the OS thread stuck in `getaddrinfo`, so the slot stays taken until then.
fn spawn_lookup<T: Send + 'static>(permit: &ProbePermit, lookup: impl FnOnce() -> T + Send + 'static) -> tokio::task::JoinHandle<T> {
    let permit = Arc::clone(permit);
    tokio::task::spawn_blocking(move || {
        let result = lookup();
        drop(permit);
        result
    })
}

fn resolve_blocking(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    (host, port).to_socket_addrs().map(Iterator::collect)
}

// --- Commands ---

#[tauri::command]
pub async fn pandaos_load() -> Result<Snapshot> {
    crate::blocking(|| Ok(snapshot_of(&load_in(&mut *store()?)?))).await
}

#[tauri::command]
pub async fn pandaos_save_target(target: TargetInput) -> Result<SaveResult> {
    crate::blocking(move || save_in(&mut *store()?, target, now_ms())).await
}

#[tauri::command]
pub async fn pandaos_delete_target(id: String) -> Result<Snapshot> {
    crate::blocking(move || delete_in(&mut *store()?, &id)).await
}

#[tauri::command]
pub async fn pandaos_probe_ssh(host: String, port: u16) -> Result<SshProbe> {
    let permit = probe_permit(&PROBE_SEMAPHORE, PROBE_WAIT).await?;
    probe_ssh_inner(&host, port, &permit).await
}

#[tauri::command]
pub async fn pandaos_probe_boat(api_url: String) -> Result<BoatProbe> {
    let permit = probe_permit(&PROBE_SEMAPHORE, PROBE_WAIT).await?;
    probe_boat_inner(&api_url, &permit).await
}

const INSTALL_LOCK_FILE: &str = "pandaos-install-locks.json";
const INSTALL_LOCK_LABEL: &str = "PandaOS install chat locks";
const INSTALL_MODE_ERROR: &str = "PandaOS OS-install chats stay locked in Ask first mode so every disk-writing command requires your approval.";

#[derive(Deserialize)]
pub(crate) struct InstallLock { pub session_id: String, pub host: String, pub operation: String }

pub(crate) fn load_install_locks(dir: &Path) -> Result<Vec<InstallLock>> {
    crate::secret_store::load(&dir.join(INSTALL_LOCK_FILE), INSTALL_LOCK_LABEL)
}

pub(crate) fn is_install_locked_in(dir: &Path, session_id: &str) -> bool {
    load_install_locks(dir).map_or(true, |locks| locks.iter().any(|lock| lock.session_id == session_id))
}

pub(crate) fn enforce_install_mode_lock(mode: Option<&str>, auto_writes: bool, is_locked: impl FnOnce() -> Result<bool>) -> Result<()> {
    if (auto_writes || mode.is_some_and(|mode| mode != "ask")) && is_locked()? { Err(INSTALL_MODE_ERROR.into()) } else { Ok(()) }
}

// Match PROMPTING_STANDARD_HARNESSES in src/pandaos-core.ts.
pub(crate) fn enforce_install_provider_lock(provider: &str, is_locked: impl FnOnce() -> Result<bool>) -> Result<()> {
    if !matches!(provider, "claude" | "glm" | "mimo" | "alibaba" | "grok" | "pi" | "omp" | "cline" | "kilo" | "hermes" | "antigravity" | "github-copilot" | "vibe") && is_locked()? {
        return Err("Choose a harness whose standard mode prompts for approval before installing PandaOS.".into());
    }
    Ok(())
}

pub(crate) fn validate_install_operation(operation: &str) -> Result<()> {
    if matches!(operation, "install-remote" | "install-usb") { Ok(()) } else { Err("Choose a PandaOS OS-install operation.".into()) }
}

#[cfg(test)]
#[path = "pandaos_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "pandaos_probe_tests.rs"]
mod probe_tests;
