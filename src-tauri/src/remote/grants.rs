//! What each paired device may do on this computer (scoped pairing). A device seen for
//! the first time waits for the user's approval here before any request is served.
//!
//! Scopes, narrowest first: `pending` (nothing; a new device or one whose key changed),
//! `view` (read-only), `control` (view plus driving existing tasks and answering
//! approvals) and `full` (everything, including starting tasks and merging pull
//! requests). `blocked` is refused outright and stays blocked when its key changes.
//! A grant belongs to a device id and the fingerprint of its public key. Grants live in a
//! 0600 JSON file in the app data dir (`connect-grants.json`, via `secret_store`). A running
//! host re-reads that file when it changes, so `pandacode serve --grant` / `--revoke` from a
//! shell (`admin.rs`) take effect without a restart.
//!
//! A device revoked at the relay disappears from presence; its grant here goes with it
//! (`revoked.rs`), so re-pairing the same id and key starts over as `pending`.
use super::methods::Access;
use super::{config, crypto, remote};
use crate::Result;
use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::Emitter;

pub(crate) mod admin;
mod offers;
#[cfg(test)]
pub(crate) use offers::trusted as offers_trusted;
mod revoked;
pub(super) use revoked::complete_list;
mod watch;
pub(crate) use watch::{full_keys, watch_full, Watch};
#[cfg(all(test, unix))]
pub(crate) use watch::{watch_keys, FullKeys};

const FILE: &str = "connect-grants.json";
const LABEL: &str = "PandaCode Connect device grants";
/// How long a pairing code stays valid, and how many wrong guesses end it.
const CODE_TTL: i64 = 10 * 60;
const MAX_TRIES: u8 = 5;
pub(crate) const REDEEM: &str = "pair.redeem";
const INVALID_CODE: &str = "That pairing code is not valid or has expired.";

const VIEW: [&str; 18] = [
    "subscribe", "tasks.list", "task.messages", "task.changes", "task.diff", "task.attachment", "task.workspaceImage", "projects.icons", "providers.list", "providers.models",
    "task.team", "task.workerMessages", "bots.list", "bot.thread", "task.startStatus", "task.pull", "task.pullDiff", "batch",
];
const CONTROL: [&str; 10] = ["task.send", "task.steer", "task.stop", "task.teamResume", "task.configure", "approval.respond", "input.respond", "image.put", "task.cancelStart", "task.pullDetect"];
/// Needs `full`: starting work, merging, and acting as a bot. Anything not listed anywhere
/// is `full`-only too.
#[cfg(test)]
const FULL_ONLY: [&str; 4] = ["task.start", "task.pullMerge", "bot.message", "bot.pause"];

/// A `methods/` registry method's declared grant; built-in methods are listed above.
fn registry_access(method: &str) -> Option<Access> {
    super::methods::find(method).map(|method| method.access)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scope {
    #[default]
    Pending,
    View,
    Control,
    Full,
    Blocked,
}

impl Scope {
    fn parse(text: &str) -> Result<Scope> {
        Ok(match text {
            "pending" => Scope::Pending,
            "view" => Scope::View,
            "control" => Scope::Control,
            "full" => Scope::Full,
            "blocked" => Scope::Blocked,
            _ => return Err("Unknown access level.".into()),
        })
    }

    fn name(self) -> &'static str {
        match self {
            Scope::Pending => "pending",
            Scope::View => "view",
            Scope::Control => "control",
            Scope::Full => "full",
            Scope::Blocked => "blocked",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Scope::Pending | Scope::Blocked => 0,
            Scope::View => 1,
            Scope::Control => 2,
            Scope::Full => 3,
        }
    }

    /// Whether an approved scope may call `method`. Pending and blocked devices never do
    /// (a pending one may redeem a code, which `decide` handles).
    fn allows(self, method: &str) -> bool {
        match self {
            Scope::Pending | Scope::Blocked => false,
            Scope::Full => true,
            Scope::View => VIEW.contains(&method) || registry_access(method) == Some(Access::View),
            Scope::Control => VIEW.contains(&method) || CONTROL.contains(&method) || matches!(registry_access(method), Some(Access::View | Access::Control)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    scope: Scope,
    /// Fingerprint of the public key the scope was granted to.
    fingerprint: String,
    #[serde(default)]
    name: String,
    /// The relay grant offer (`offers.rs`) this entry last applied: each offer applies once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offer: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    devices: BTreeMap<String, Entry>,
    /// Set once when an app from before scoped pairing is upgraded: the devices in the first
    /// presence frame after that are adopted as `full` so nobody is locked out. Cleared by
    /// that frame whatever it lists, so a device registered later always waits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    adopt: bool,
}

/// A device on the account as presence lists it.
#[derive(Debug, Clone, PartialEq)]
struct Peer {
    id: String,
    name: String,
    platform: String,
    fingerprint: String,
    online: bool,
    /// The relay's Control grant offer for this device (`offers.rs`), when it lists one.
    offer: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Allow,
    /// Waiting for approval; `announce` is true the first time this key is seen.
    Pending { announce: bool },
    Denied(Scope),
}

struct Code {
    digits: String,
    scope: Scope,
    expires: i64,
    tries: u8,
}

/// What the grants file looked like when this process last read it: `secret_store::update`
/// renames a new file into place, so any write changes it. The inner `None` is no file.
type Stamp = Option<(u64, u64, u64, i64, i64)>;

fn stamp(dir: &Path) -> Stamp {
    let meta = std::fs::metadata(dir.join(FILE)).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
    }
    #[cfg(not(unix))]
    {
        let nanos = meta.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |since| since.as_nanos() as i64);
        Some((0, 0, meta.len(), nanos, 0))
    }
}

/// `ours` (this process's store, changed since it matched `base`) on top of `theirs` (the file
/// now): a device or flag this process changed keeps its value, everything else is the file's.
/// Another process (`serve --grant`) may have written the file meanwhile.
fn merge(base: &Store, ours: &Store, theirs: Store) -> Store {
    let mut devices = theirs.devices;
    let ids: std::collections::BTreeSet<&String> = base.devices.keys().chain(ours.devices.keys()).collect();
    for id in ids {
        let mine = ours.devices.get(id);
        if mine == base.devices.get(id) {
            continue;
        }
        match mine {
            Some(entry) => devices.insert(id.clone(), entry.clone()),
            None => devices.remove(id),
        };
    }
    let adopt = if ours.adopt == base.adopt { theirs.adopt } else { ours.adopt };
    Store { devices, adopt }
}

#[derive(Default)]
struct Grants {
    store: Store,
    code: Option<Code>,
    /// `id|fingerprint` pairs already announced in this run.
    announced: HashSet<String>,
    dirty: bool,
    /// The store as last read from or written to the file, to merge with what others wrote.
    base: Store,
    /// The file's stamp when last read; `None` reads it again on next use.
    seen: Option<Stamp>,
}

impl Grants {
    fn load(dir: &Path) -> Grants {
        let seen = stamp(dir);
        let store: Store = crate::secret_store::load(&dir.join(FILE), LABEL).unwrap_or_else(|error| {
            eprintln!("{error}");
            Store::default()
        });
        Grants { base: store.clone(), store, seen: Some(seen), ..Default::default() }
    }

    /// Picks up a file another process replaced (`serve --grant`), keeping this process's
    /// own unsaved changes. One `stat` when nothing changed.
    fn sync(&mut self, dir: &Path) {
        let now = stamp(dir);
        if self.seen == Some(now) {
            return;
        }
        self.seen = Some(now);
        match crate::secret_store::load::<Store>(&dir.join(FILE), LABEL) {
            Ok(disk) => {
                self.store = merge(&self.base, &self.store, disk.clone());
                self.base = disk;
            }
            Err(error) => eprintln!("{error}"),
        }
    }

    /// Writes this process's changes over the current file (merged, under the file lock).
    fn save(&mut self, dir: &Path) {
        let mut written = None;
        let (base, ours) = (&self.base, &self.store);
        let saved = crate::secret_store::update(dir, FILE, LABEL, |theirs: Store| {
            let next = merge(base, ours, theirs);
            written = Some(next.clone());
            next
        });
        match (saved, written) {
            (Ok(()), Some(next)) => {
                self.base = next.clone();
                self.store = next;
            }
            (Err(error), _) => eprintln!("{error}"),
            (Ok(()), None) => {}
        }
        // Re-read next time: another writer may have come right after this one.
        self.seen = None;
    }

    /// The scope in force: the stored one only while the device still has the key it was
    /// granted to (`blocked` holds whatever the key).
    fn scope_of(&self, peer: &Peer) -> Scope {
        match self.store.devices.get(&peer.id) {
            Some(entry) if entry.scope == Scope::Blocked => Scope::Blocked,
            Some(entry) if !peer.fingerprint.is_empty() && entry.fingerprint == peer.fingerprint => entry.scope,
            _ => Scope::Pending,
        }
    }

    /// The offer an entry for `peer` keeps when it is rewritten: an applied offer stays used.
    fn used_offer(&self, peer: &Peer) -> Option<String> {
        self.store.devices.get(&peer.id).and_then(|entry| entry.offer.clone())
    }

    fn set(&mut self, peer: &Peer, scope: Scope) {
        let offer = self.used_offer(peer);
        self.store.devices.insert(peer.id.clone(), Entry { scope, fingerprint: peer.fingerprint.clone(), name: peer.name.clone(), offer });
        self.announced.remove(&format!("{}|{}", peer.id, peer.fingerprint));
        self.dirty = true;
    }

    /// Records a waiting device (once per key) and says whether this is its first sighting.
    fn note_pending(&mut self, peer: &Peer) -> bool {
        let waiting = self.store.devices.get(&peer.id).is_some_and(|entry| entry.scope == Scope::Pending && entry.fingerprint == peer.fingerprint && entry.name == peer.name);
        if !waiting {
            let offer = self.used_offer(peer);
            self.store.devices.insert(peer.id.clone(), Entry { scope: Scope::Pending, fingerprint: peer.fingerprint.clone(), name: peer.name.clone(), offer });
            self.dirty = true;
        }
        self.announced.insert(format!("{}|{}", peer.id, peer.fingerprint))
    }

    fn decide(&mut self, peer: &Peer, method: &str) -> Verdict {
        match self.scope_of(peer) {
            Scope::Blocked => Verdict::Denied(Scope::Blocked),
            Scope::Pending if method == REDEEM => Verdict::Allow,
            Scope::Pending => Verdict::Pending { announce: self.note_pending(peer) },
            scope if scope.allows(method) => Verdict::Allow,
            scope => Verdict::Denied(scope),
        }
    }

    /// The one-time upgrade, run on the first presence frame only: devices already on the
    /// account keep full access.
    fn adopt(&mut self, peers: &[Peer]) {
        if !self.store.adopt {
            return;
        }
        for peer in peers.iter().filter(|peer| !peer.fingerprint.is_empty()) {
            self.store.devices.entry(peer.id.clone()).or_insert_with(|| Entry { scope: Scope::Full, fingerprint: peer.fingerprint.clone(), name: peer.name.clone(), offer: None });
        }
        self.store.adopt = false;
        self.dirty = true;
    }

    fn blocks(&self, device: &str) -> bool {
        self.store.devices.get(device).is_some_and(|entry| entry.scope == Scope::Blocked)
    }

    /// Starts (replacing any earlier) a single-use code for `scope`; returns its expiry.
    fn new_code(&mut self, scope: Scope, digits: String, now: i64) -> i64 {
        let expires = now + CODE_TTL;
        self.code = Some(Code { digits, scope, expires, tries: 0 });
        expires
    }

    fn redeem(&mut self, peer: &Peer, input: &str, now: i64) -> Result<Scope> {
        if self.scope_of(peer) == Scope::Blocked {
            return Err(INVALID_CODE.into());
        }
        let given: String = input.chars().filter(char::is_ascii_digit).collect();
        let Some(code) = self.code.as_mut().filter(|code| code.expires > now) else {
            self.code = None;
            return Err(INVALID_CODE.into());
        };
        let same = given.len() == code.digits.len() && given.bytes().zip(code.digits.bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0;
        if !same {
            code.tries += 1;
            if code.tries >= MAX_TRIES {
                self.code = None;
            }
            return Err(INVALID_CODE.into());
        }
        let granted = self.code.take().map(|code| code.scope).unwrap_or_default();
        let current = self.scope_of(peer);
        let scope = if current.rank() >= granted.rank() { current } else { granted };
        self.set(peer, scope);
        Ok(scope)
    }

    /// Every device with its scope, devices waiting for a decision first.
    fn view(&self, peers: &[Peer]) -> Vec<Value> {
        let mut rows: Vec<(bool, Value)> = peers
            .iter()
            .map(|peer| {
                let scope = self.scope_of(peer);
                let requested = self.store.devices.get(&peer.id).is_some_and(|entry| entry.scope == Scope::Blocked || entry.fingerprint == peer.fingerprint);
                let waiting = scope == Scope::Pending && requested;
                (waiting, json!({"deviceId": peer.id, "name": peer.name, "platform": peer.platform, "fingerprint": peer.fingerprint, "scope": scope.name(), "online": peer.online, "requested": requested}))
            })
            .collect();
        rows.sort_by_key(|(waiting, _)| !waiting);
        rows.into_iter().map(|(_, row)| row).collect()
    }
}

/// A pending device's refusal, with what to do about it: grant Control, or Full for a method
/// only Full may call (agent sign-in, starting tasks). Starts with `Waiting for approval on
/// <host>.`, which the app matches (src/main.ts `scopeRefusal`).
pub(super) fn waiting_for_approval(host: &str, device: &str, method: &str) -> String {
    let need = if method_access(method) == "full" { "full" } else { "control" };
    format!(
        "Waiting for approval on {host}. Next: grant this device (ID {device}) {need} access there: in PandaCode, Remote access › Devices; on a PandaOS server, the desktop menu PandaCode Connect › Change device access, or `sudo panda-connect grant {device} {need}`."
    )
}

/// A request beyond the device's approved scope (or a blocked device's), as a user-facing refusal.
/// Says what the scope it has allows and how to raise it, like [`waiting_for_approval`]: the PandaOS
/// desktop menu first, then the command with this device's id and the level `method` needs. The
/// openings (`can only view tasks on <host>`, `is not allowed to do that on <host>`) are what the app
/// matches (src/main.ts `scopeRefusal`).
pub(super) fn refusal(scope: Scope, host: &str, device: &str, method: &str) -> String {
    let need = method_access(method);
    let how = format!(
        "Next: give this device (ID {device}) {need} access there: in PandaCode, Remote access › Devices; on a PandaOS server, the desktop menu PandaCode Connect › Change device access › {}, or `sudo panda-connect grant {device} {need}`.",
        capitalized(need)
    );
    match scope {
        Scope::Blocked => format!("{host} has blocked this device."),
        // Agent sign-in (methods/agents.rs) starts no task: say what it needs, not what tasks need.
        _ if method.starts_with("agents.signIn.") => format!("Signing agents in on {host} needs Full access. {how}"),
        Scope::View => format!("This device can only view tasks on {host}. {how}"),
        Scope::Control => format!(
            "This device is not allowed to do that on {host}: it has Control, which follows and steers existing tasks; starting new tasks needs Full. {how}"
        ),
        _ => format!("This device is not allowed to do that on {host}. {how}"),
    }
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

struct Snapshot {
    dir: PathBuf,
    host: String,
    peers: Vec<Peer>,
    /// Whether `peers` is the account's whole device list (see [`revoked`]).
    complete: bool,
    /// Whether this host applies the relay's grant offers ([`offers::trusted`]).
    offers: bool,
}

/// The account's other devices as presence lists them. Takes and releases the remote lock.
fn snapshot(app: &tauri::AppHandle) -> Snapshot {
    let state = remote(app);
    let inner = state.lock();
    let peers = peers_of(&inner.devices, &inner.settings.device_id);
    let complete = revoked::complete_list(inner.presence, &inner.devices, &inner.settings.device_id);
    let offers = offers::trusted(&inner.settings, config::build().as_ref(), inner.attested_key.as_deref());
    Snapshot { dir: state.dir.clone(), host: config::device_name(), peers, complete, offers }
}

/** The account's devices other than `own_id`, as the grants see them. */
fn peers_of(devices: &[super::Device], own_id: &str) -> Vec<Peer> {
    devices
        .iter()
        .filter(|device| device.id != own_id)
        .map(|device| Peer { id: device.id.clone(), name: device.name.clone(), platform: device.platform.clone(), fingerprint: crypto::fingerprint(&device.public_key), online: device.online, offer: offers::offer_id(device.host_grant.as_ref()) })
        .collect()
}

/// Tests (relay_live_tests.rs): what [`presence`] does with the relay's grant offers for one device list, without
/// the app: applies them to the grants in `dir` only when this host trusts its relay ([`offers::trusted`] with the
/// connection's `build` and the key its relay `attested`). Returns the ids granted.
#[cfg(all(test, unix))]
pub(crate) fn apply_offers_in(dir: &Path, devices: &[super::Device], settings: &config::Settings, build: Option<&config::Build>, attested: Option<&str>) -> Vec<String> {
    if !offers::trusted(settings, build, attested) {
        return Vec::new();
    }
    let mut grants = Grants::load(dir);
    let granted = grants.apply_offers(&peers_of(devices, &settings.device_id));
    if std::mem::take(&mut grants.dirty) {
        grants.save(dir);
    }
    granted
}

/// Tests: the approved scope `device` holds in the grants in `dir` (`view`, `control`, `full`), as `host.hello` reports it.
#[cfg(all(test, unix))]
pub(crate) fn scope_in(dir: &Path, device: &super::Device) -> Option<&'static str> {
    let peer = peers_of(std::slice::from_ref(device), "").pop()?;
    approved_name(Grants::load(dir).scope_of(&peer))
}

static GRANTS: Mutex<Option<Grants>> = Mutex::new(None);

/// Runs `f` on the grants (re-read first if the file changed) and saves them afterwards when
/// it changed them.
fn with<R>(dir: &Path, f: impl FnOnce(&mut Grants) -> R) -> R {
    let mut guard = GRANTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let grants = guard.get_or_insert_with(|| Grants::load(dir));
    grants.sync(dir);
    let result = f(grants);
    if std::mem::take(&mut grants.dirty) {
        grants.save(dir);
    }
    result
}

/// Called by `config::load` once, on the first launch after scoped pairing shipped, for a
/// computer that already had remote control on.
pub(crate) fn seed_adopt(dir: &Path) -> Result<()> {
    crate::secret_store::update(dir, FILE, LABEL, |store: Store| Store { adopt: true, ..store })
}

/// Called on every presence frame (never on the HTTP device list): the first one after an
/// upgrade adopts the devices it lists (`Grants::adopt`), every one forgets the grants of
/// devices the relay no longer lists (revoked there; `Grants::forget_revoked`), and on the
/// server's own relay it applies the Control grants SSH approvals bound (`Grants::apply_offers`).
pub(crate) fn presence(app: &tauri::AppHandle) {
    let snap = snapshot(app);
    let (adopted, forgotten, offered) = with(&snap.dir, |grants| {
        let adopting = grants.store.adopt;
        grants.adopt(&snap.peers);
        let forgotten = if snap.complete { grants.forget_revoked(&snap.peers) } else { Vec::new() };
        let offered = if snap.offers { grants.apply_offers(&snap.peers) } else { Vec::new() };
        (adopting, forgotten, offered)
    });
    if !forgotten.is_empty() {
        super::diagnostics::record("grants.revoked", format!("{} device grant(s) removed: revoked at the relay ({})", forgotten.len(), forgotten.join(", ")));
    }
    if !offered.is_empty() {
        super::diagnostics::record("grants.offered", offered_note(&offered));
    }
    if adopted || !forgotten.is_empty() || !offered.is_empty() {
        emit_grants(app);
    }
}

/// The diagnostics line for Control grants applied from SSH approvals: which device ids got Control,
/// not only how many, so the host's log answers "who can drive this computer" on its own.
fn offered_note(devices: &[String]) -> String {
    format!("Control granted to {} device(s) approved over SSH on this server's relay: {}", devices.len(), devices.join(", "))
}

/// Whether the user blocked `device` here.
pub(crate) fn is_blocked(app: &tauri::AppHandle, device: &str) -> bool {
    with(&remote(app).dir, |grants| grants.blocks(device))
}

fn emit_grants(app: &tauri::AppHandle) {
    let snap = snapshot(app);
    let list = with(&snap.dir, |grants| grants.view(&snap.peers));
    let _ = app.emit("remote://device-grants", list);
}

/// Ok when `device` may call `method` on this host. Locks the remote state itself: call
/// it after `admit`'s guard is dropped, for a batch also once per inner method.
pub(crate) fn check(app: &tauri::AppHandle, device: &str, method: &str) -> Result<()> {
    let snap = snapshot(app);
    let peer = snap.peers.iter().find(|peer| peer.id == device).ok_or(super::UNKNOWN_DEVICE)?;
    let (answer, announce) = with(&snap.dir, |grants| answer(grants, peer, &snap.host, method));
    if announce {
        let _ = app.emit("remote://device-pending", json!({"deviceId": peer.id, "name": peer.name, "fingerprint": peer.fingerprint}));
        emit_grants(app);
    }
    answer
}

/// [`check`]'s decision and its wording, and whether to announce a newly pending device.
fn answer(grants: &mut Grants, peer: &Peer, host: &str, method: &str) -> (Result<()>, bool) {
    match grants.decide(peer, method) {
        Verdict::Allow => (Ok(()), false),
        Verdict::Pending { announce } => (Err(waiting_for_approval(host, &peer.id, method)), announce),
        Verdict::Denied(scope) => (Err(refusal(scope, host, &peer.id, method)), false),
    }
}

/// [`answer`] for a device holding `scope`: the real decision and wording, for tests elsewhere.
#[cfg(all(test, unix))]
pub(crate) fn answer_as(scope: Scope, host: &str, device: &str, method: &str) -> Result<()> {
    let mut grants = Grants::default();
    let peer = Peer { id: device.into(), name: "Laptop".into(), platform: "macOS".into(), fingerprint: "fp-laptop".into(), online: true, offer: None };
    grants.set(&peer, scope);
    answer(&mut grants, &peer, host, method).0
}

/// The approved scope `device` holds here as `host.hello` reports it (`view`, `control` or
/// `full`); `None` for a pending, blocked or unknown device. Never announces a pending one.
pub(crate) fn scope_name(app: &tauri::AppHandle, device: &str) -> Option<&'static str> {
    let snap = snapshot(app);
    let peer = snap.peers.iter().find(|peer| peer.id == device)?;
    approved_name(with(&snap.dir, |grants| grants.scope_of(peer)))
}

fn approved_name(scope: Scope) -> Option<&'static str> {
    matches!(scope, Scope::View | Scope::Control | Scope::Full).then(|| scope.name())
}

/// The narrowest scope that may call `method` (`view`, `control` or `full`), as `host.hello`
/// lists it: anything unlisted is `full`-only, as in [`Scope::allows`].
pub(crate) fn method_access(method: &str) -> &'static str {
    if Scope::View.allows(method) {
        "view"
    } else if Scope::Control.allows(method) {
        "control"
    } else {
        "full"
    }
}

/// Host side of `pair.redeem`: the device sent the code shown here. Returns `{scope}`.
pub(crate) fn redeem(app: &tauri::AppHandle, device: &str, params: &Value) -> Result<Value> {
    let snap = snapshot(app);
    let peer = snap.peers.iter().find(|peer| peer.id == device).ok_or(super::UNKNOWN_DEVICE)?;
    let code = params["code"].as_str().filter(|code| code.len() <= 32).ok_or(INVALID_CODE)?;
    let scope = with(&snap.dir, |grants| grants.redeem(peer, code, chrono::Utc::now().timestamp()))?;
    let _ = app.emit("remote://pair-code-used", json!({"deviceId": peer.id, "name": peer.name, "scope": scope.name()}));
    emit_grants(app);
    Ok(json!({"scope": scope.name()}))
}

fn random_code() -> String {
    loop {
        let n = OsRng.next_u32();
        // 4_294_000_000 is a multiple of a million, so the digits are uniform.
        if n < 4_294_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

/// Every known device with its scope (`pending`, `full`, `control`, `view`, `blocked`).
#[tauri::command]
pub async fn remote_device_grants(app: tauri::AppHandle) -> Result<Value> {
    let snap = snapshot(&app);
    Ok(Value::Array(with(&snap.dir, |grants| grants.view(&snap.peers))))
}

/// Sets a device's scope; `pending` devices become usable once given another scope.
#[tauri::command]
pub async fn remote_set_device_grant(app: tauri::AppHandle, device_id: String, scope: String) -> Result<()> {
    let scope = Scope::parse(&scope)?;
    let snap = snapshot(&app);
    let peer = snap.peers.iter().find(|peer| peer.id == device_id).ok_or(super::UNKNOWN_DEVICE)?;
    with(&snap.dir, |grants| grants.set(peer, scope));
    if approved_name(scope).is_none() {
        super::host::unsubscribe(&app, &device_id);
    }
    emit_grants(&app);
    Ok(())
}

/// Shows a one-time code (valid 10 minutes) that gives a new device `scope` when entered
/// there. A new code replaces the old one.
#[tauri::command]
pub async fn remote_pair_code(app: tauri::AppHandle, scope: String) -> Result<Value> {
    let scope = Scope::parse(&scope)?;
    if !matches!(scope, Scope::View | Scope::Control | Scope::Full) {
        return Err("A pairing code can give view, control or full access.".into());
    }
    let snap = snapshot(&app);
    let (digits, now) = (random_code(), chrono::Utc::now().timestamp());
    let expires = with(&snap.dir, |grants| grants.new_code(scope, digits.clone(), now));
    Ok(json!({"code": digits, "scope": scope.name(), "expiresAt": expires * 1000}))
}

#[tauri::command]
pub async fn remote_pair_code_cancel(app: tauri::AppHandle) -> Result<()> {
    let snap = snapshot(&app);
    with(&snap.dir, |grants| grants.code = None);
    Ok(())
}

/// Viewer side: sends the code shown on `device_id` (a host) over the encrypted channel.
/// Returns `{scope}` when the host accepted it.
#[tauri::command]
pub async fn remote_pair_redeem(app: tauri::AppHandle, device_id: String, code: String) -> Result<Value> {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    if digits.len() != 6 {
        return Err("Enter the 6-digit code shown on the other computer.".into());
    }
    super::client::call(&app, &device_id, REDEEM, json!({"code": digits})).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(id: &str, fingerprint: &str) -> Peer {
        Peer { id: id.into(), name: format!("Device {id}"), platform: "iOS".into(), fingerprint: fingerprint.into(), online: true, offer: None }
    }

    fn granted(grants: &mut Grants, id: &str, fingerprint: &str, scope: Scope) -> Peer {
        let peer = peer(id, fingerprint);
        grants.set(&peer, scope);
        peer
    }

    #[test]
    fn the_offer_log_names_every_device_that_got_control() {
        let ids = vec!["0b5c0000-0000-4000-8000-0000000000a1".to_owned(), "0b5c0000-0000-4000-8000-0000000000a2".to_owned()];
        let note = offered_note(&ids);
        assert!(note.starts_with("Control granted to 2 device(s)"), "{note}");
        assert!(ids.iter().all(|id| note.contains(id.as_str())), "{note}");
    }

    #[test]
    fn scope_matrix_covers_every_host_method() {
        for method in super::super::host::METHODS {
            let listed = VIEW.contains(&method) || CONTROL.contains(&method) || FULL_ONLY.contains(&method) || method == REDEEM;
            assert!(listed, "{method} is not classified in grants.rs");
        }
        let mut seen = HashSet::new();
        for method in VIEW.iter().chain(&CONTROL).chain(&FULL_ONLY) {
            assert!(seen.insert(*method), "{method} is listed twice");
        }
        for method in VIEW.iter().chain(&CONTROL) {
            assert!(super::super::host::METHODS.contains(method), "{method} is not a host method");
        }
        // Registry methods classify themselves and are never also listed here.
        for method in super::super::methods::all() {
            assert!(!seen.contains(method.name) && method.name != REDEEM, "{} is both a registry and a grants.rs method", method.name);
        }
        for method in super::super::host::all_methods() {
            let classified = VIEW.contains(&method) || CONTROL.contains(&method) || FULL_ONLY.contains(&method) || method == REDEEM || registry_access(method).is_some();
            assert!(classified, "{method} has no grant");
        }
    }

    #[test]
    fn method_access_names_the_narrowest_scope() {
        assert_eq!(method_access("tasks.list"), "view");
        assert_eq!(method_access("host.hello"), "view");
        assert_eq!(method_access("task.send"), "control");
        assert_eq!(method_access("task.start"), "full");
        assert_eq!(method_access("nope.nothing"), "full");
        for method in super::super::host::all_methods() {
            let access = method_access(method);
            let scope = Scope::parse(access).unwrap();
            assert!(scope.allows(method), "{method}");
            assert_eq!(access == "view", Scope::View.allows(method), "{method}");
        }
        assert_eq!(approved_name(Scope::Control), Some("control"));
        assert_eq!(approved_name(Scope::Pending), None);
        assert_eq!(approved_name(Scope::Blocked), None);
    }

    #[test]
    fn registry_methods_are_allowed_by_their_declared_access() {
        for method in super::super::methods::all() {
            let (view, control) = match method.access {
                Access::View => (true, true),
                Access::Control => (false, true),
                Access::Full => (false, false),
            };
            assert_eq!(Scope::View.allows(method.name), view, "{}", method.name);
            assert_eq!(Scope::Control.allows(method.name), control, "{}", method.name);
            assert!(Scope::Full.allows(method.name), "{}", method.name);
            assert!(!Scope::Pending.allows(method.name) && !Scope::Blocked.allows(method.name), "{}", method.name);
        }
        assert!(Scope::View.allows("host.hello"));
    }

    #[test]
    fn each_scope_allows_exactly_its_methods() {
        for method in VIEW {
            assert!(Scope::View.allows(method) && Scope::Control.allows(method) && Scope::Full.allows(method), "{method}");
        }
        for method in CONTROL {
            assert!(!Scope::View.allows(method) && Scope::Control.allows(method) && Scope::Full.allows(method), "{method}");
        }
        for method in FULL_ONLY {
            assert!(!Scope::View.allows(method) && !Scope::Control.allows(method) && Scope::Full.allows(method), "{method}");
        }
        for scope in [Scope::Pending, Scope::Blocked] {
            for method in VIEW.iter().chain(&CONTROL).chain(&FULL_ONLY) {
                assert!(!scope.allows(method), "{method}");
            }
        }
        // Unknown methods are for full only.
        assert!(Scope::Full.allows("something.new"));
        assert!(!Scope::Control.allows("something.new") && !Scope::View.allows("something.new"));
        assert!(!Scope::Control.allows("task.start") && !Scope::Control.allows("task.pullMerge"));
    }

    #[test]
    fn a_new_device_waits_and_is_announced_once() {
        let mut grants = Grants::default();
        let phone = peer("phone", "aa11");
        assert_eq!(grants.decide(&phone, "tasks.list"), Verdict::Pending { announce: true });
        assert_eq!(grants.decide(&phone, "subscribe"), Verdict::Pending { announce: false });
        assert!(grants.dirty);
        assert_eq!(grants.store.devices["phone"].scope, Scope::Pending);
        assert_eq!(grants.decide(&phone, REDEEM), Verdict::Allow);
        grants.set(&phone, Scope::View);
        assert_eq!(grants.decide(&phone, "tasks.list"), Verdict::Allow);
        assert_eq!(grants.decide(&phone, "task.send"), Verdict::Denied(Scope::View));
    }

    #[test]
    fn a_changed_key_falls_back_to_pending() {
        let mut grants = Grants::default();
        granted(&mut grants, "phone", "aa11", Scope::Full);
        assert_eq!(grants.decide(&peer("phone", "aa11"), "task.start"), Verdict::Allow);
        let swapped = peer("phone", "bb22");
        assert_eq!(grants.scope_of(&swapped), Scope::Pending);
        assert_eq!(grants.decide(&swapped, "tasks.list"), Verdict::Pending { announce: true });
        assert_eq!(grants.store.devices["phone"].fingerprint, "bb22");
        // The old key no longer matches the new pending entry either.
        assert_eq!(grants.scope_of(&peer("phone", "aa11")), Scope::Pending);
        // A device without a key is never approved.
        granted(&mut grants, "keyless", "", Scope::Full);
        assert_eq!(grants.scope_of(&peer("keyless", "")), Scope::Pending);
    }

    #[test]
    fn blocked_stays_blocked_across_key_changes() {
        let mut grants = Grants::default();
        granted(&mut grants, "phone", "aa11", Scope::Blocked);
        for key in ["aa11", "bb22"] {
            assert_eq!(grants.decide(&peer("phone", key), "tasks.list"), Verdict::Denied(Scope::Blocked));
            assert_eq!(grants.decide(&peer("phone", key), REDEEM), Verdict::Denied(Scope::Blocked));
        }
        grants.new_code(Scope::Full, "123456".into(), 0);
        assert!(grants.redeem(&peer("phone", "aa11"), "123456", 1).is_err());
        assert!(grants.code.is_some());
    }

    #[test]
    fn upgrade_adopts_present_devices_as_full_once() {
        let mut grants = Grants { store: Store { adopt: true, ..Default::default() }, ..Default::default() };
        let known = [peer("laptop", "aa11"), peer("nas", "bb22")];
        grants.adopt(&known);
        assert!(!grants.store.adopt && grants.dirty);
        assert_eq!(grants.decide(&known[0], "task.start"), Verdict::Allow);
        // A device that shows up afterwards starts pending, and its key still binds.
        grants.adopt(&[peer("new", "cc33")]);
        assert_eq!(grants.decide(&peer("new", "cc33"), "tasks.list"), Verdict::Pending { announce: true });
        assert_eq!(grants.scope_of(&peer("laptop", "other")), Scope::Pending);
    }

    #[test]
    fn an_empty_first_presence_still_ends_adoption() {
        let mut grants = Grants { store: Store { adopt: true, ..Default::default() }, ..Default::default() };
        grants.adopt(&[]);
        assert!(!grants.store.adopt && grants.dirty, "only the first presence frame adopts");
        grants.adopt(&[peer("later", "dd44")]);
        assert_eq!(grants.scope_of(&peer("later", "dd44")), Scope::Pending);
    }

    #[test]
    fn only_a_blocked_device_is_blocked() {
        let mut grants = Grants::default();
        grants.set(&peer("phone", "aa11"), Scope::Blocked);
        grants.set(&peer("laptop", "bb22"), Scope::Full);
        grants.note_pending(&peer("new", "cc33"));
        assert!(grants.blocks("phone"));
        assert!(!grants.blocks("laptop") && !grants.blocks("new") && !grants.blocks("unknown"));
    }

    #[test]
    fn seeding_and_saving_round_trip_through_the_private_file() {
        let dir = std::env::temp_dir().join(format!("pandacode-grants-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        seed_adopt(&dir).unwrap();
        let mut grants = Grants::load(&dir);
        assert!(grants.store.adopt);
        grants.adopt(&[peer("laptop", "aa11")]);
        let store = grants.store.clone();
        crate::secret_store::update(&dir, FILE, LABEL, |_: Store| store).unwrap();
        let reloaded = Grants::load(&dir);
        assert!(!reloaded.store.adopt);
        assert_eq!(reloaded.scope_of(&peer("laptop", "aa11")), Scope::Full);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(dir.join(FILE), "{nope").unwrap();
        assert_eq!(Grants::load(&dir).store, Store::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_code_is_single_use_and_expires() {
        let mut grants = Grants::default();
        let phone = peer("phone", "aa11");
        let expires = grants.new_code(Scope::Control, "042917".into(), 1_000);
        assert_eq!(expires, 1_000 + 600);
        assert!(grants.redeem(&phone, "000000", 1_001).is_err());
        assert_eq!(grants.scope_of(&phone), Scope::Pending);
        assert_eq!(grants.redeem(&phone, "042 917", 1_002), Ok(Scope::Control));
        assert_eq!(grants.decide(&phone, "task.send"), Verdict::Allow);
        // Used: a second device cannot reuse it.
        let other = peer("other", "bb22");
        assert!(grants.redeem(&other, "042917", 1_003).is_err());
        assert_eq!(grants.scope_of(&other), Scope::Pending);
        // Expired exactly at the deadline.
        grants.new_code(Scope::View, "111111".into(), 2_000);
        assert!(grants.redeem(&other, "111111", 2_600).is_err());
        assert!(grants.code.is_none());
        // Cancelling or replacing invalidates the old code.
        grants.new_code(Scope::View, "222222".into(), 3_000);
        grants.new_code(Scope::Full, "333333".into(), 3_001);
        assert!(grants.redeem(&other, "222222", 3_002).is_err());
        assert_eq!(grants.redeem(&other, "333333", 3_003), Ok(Scope::Full));
    }

    #[test]
    fn wrong_guesses_burn_the_code_and_redeeming_never_downgrades() {
        let mut grants = Grants::default();
        let phone = peer("phone", "aa11");
        grants.new_code(Scope::View, "424242".into(), 0);
        for _ in 0..MAX_TRIES {
            assert!(grants.redeem(&phone, "999999", 1).is_err());
        }
        assert!(grants.redeem(&phone, "424242", 2).is_err(), "the code is gone after too many wrong guesses");
        granted(&mut grants, "tablet", "dd44", Scope::Full);
        grants.new_code(Scope::View, "424242".into(), 10);
        assert_eq!(grants.redeem(&peer("tablet", "dd44"), "424242", 11), Ok(Scope::Full));
        assert!(grants.redeem(&phone, "12345", 11).is_err());
    }

    #[test]
    fn the_list_puts_waiting_devices_first_with_their_scope() {
        let mut grants = Grants::default();
        let (a, b, c) = (peer("a", "aa"), peer("b", "bb"), peer("c", "cc"));
        grants.set(&a, Scope::View);
        grants.set(&b, Scope::Blocked);
        grants.decide(&c, "tasks.list");
        let list = grants.view(&[a, b, peer("d", "dd"), c]);
        let ids: Vec<_> = list.iter().map(|row| row["deviceId"].as_str().unwrap()).collect();
        assert_eq!(ids[0], "c");
        assert_eq!(list[0]["scope"], "pending");
        assert_eq!(list[0]["requested"], true);
        let row = |id: &str| list.iter().find(|row| row["deviceId"] == id).unwrap().clone();
        assert_eq!((row("a")["scope"].clone(), row("b")["scope"].clone(), row("d")["scope"].clone(), row("d")["requested"].clone()), (json!("view"), json!("blocked"), json!("pending"), json!(false)));
    }

    #[test]
    fn the_waiting_refusal_says_how_to_grant_this_device() {
        let text = waiting_for_approval("box", "3f2a9c1e-0000-4000-8000-000000000001", "tasks.list");
        assert!(text.starts_with("Waiting for approval on box. "), "{text}");
        assert!(text.contains("sudo panda-connect grant 3f2a9c1e-0000-4000-8000-000000000001 control"), "{text}");
        assert!(text.contains("PandaCode Connect › Change device access"), "{text}");
    }

    #[test]
    fn a_control_device_is_refused_agent_sign_in_status_even_in_a_batch() {
        let mut grants = Grants::default();
        let laptop = peer("3f2a9c1e-0000-4000-8000-000000000001", "aa11bb22");
        grants.set(&laptop, Scope::Control);
        // host::handle checks the batch and then each call it names (host.rs `batch_methods`).
        assert!(answer(&mut grants, &laptop, "box", "batch").0.is_ok());
        let (status, _) = answer(&mut grants, &laptop, "box", "agents.signIn.status");
        assert!(status.unwrap_err().contains("Signing agents in on box needs Full access."));
    }

    #[test]
    fn a_pending_device_asking_to_sign_agents_in_is_told_to_grant_full() {
        let mut grants = Grants::default();
        let phone = peer("3f2a9c1e-0000-4000-8000-000000000001", "aa11bb22");
        let (sign_in, announce) = answer(&mut grants, &phone, "box", "agents.signIn.start");
        let text = sign_in.unwrap_err();
        assert!(announce);
        assert!(text.starts_with("Waiting for approval on box. "), "{text}");
        assert!(text.contains("sudo panda-connect grant 3f2a9c1e-0000-4000-8000-000000000001 full`"), "{text}");
        assert!(!text.contains("control"), "{text}");
        let (list, announce) = answer(&mut grants, &phone, "box", "tasks.list");
        assert!(!announce);
        assert!(list.unwrap_err().contains("grant 3f2a9c1e-0000-4000-8000-000000000001 control`"));
    }

    #[test]
    fn a_control_refusal_says_starting_tasks_needs_full_and_how_to_grant_it() {
        let device = "3f2a9c1e-0000-4000-8000-000000000001";
        let text = refusal(Scope::Control, "box", device, "task.start");
        assert!(text.starts_with("This device is not allowed to do that on box: it has Control"), "{text}");
        assert!(text.contains("starting new tasks needs Full"), "{text}");
        let menu = text.find("PandaCode Connect › Change device access › Full").expect("menu route");
        let command = text.find(&format!("`sudo panda-connect grant {device} full`")).expect("command");
        assert!(menu < command, "the desktop menu comes before the command: {text}");
        // A view-only device asking to steer is told the level that method needs.
        let view = refusal(Scope::View, "box", device, "task.send");
        assert!(view.starts_with("This device can only view tasks on box. "), "{view}");
        assert!(view.contains(&format!("`sudo panda-connect grant {device} control`")), "{view}");
        assert!(view.contains("Change device access › Control"), "{view}");
    }

    #[test]
    fn an_agent_sign_in_refusal_names_full_access_and_no_tasks() {
        let device = "3f2a9c1e-0000-4000-8000-000000000001";
        for scope in [Scope::View, Scope::Control, Scope::Pending] {
            for method in ["agents.signIn.status", "agents.signIn.start", "agents.signIn.code", "agents.signIn.cancel", "agents.signIn.signOut"] {
                let text = refusal(scope, "pandaos", device, method);
                assert!(text.starts_with("Signing agents in on pandaos needs Full access. "), "{text}");
                assert!(text.contains(&format!("`sudo panda-connect grant {device} full`")), "{text}");
                assert!(!text.to_lowercase().contains("task"), "{text}");
            }
        }
        assert_eq!(refusal(Scope::Blocked, "pandaos", device, "agents.signIn.start"), "pandaos has blocked this device.");
    }

    #[test]
    fn scopes_parse_by_name_and_refusals_name_the_host() {
        for scope in [Scope::Pending, Scope::View, Scope::Control, Scope::Full, Scope::Blocked] {
            assert_eq!(Scope::parse(scope.name()), Ok(scope));
        }
        assert!(Scope::parse("admin").is_err());
        assert_eq!(refusal(Scope::Blocked, "Studio", "d1", "task.start"), "Studio has blocked this device.");
        assert!(refusal(Scope::View, "Studio", "d1", "tasks.list").contains("only view"));
        assert_eq!(random_code().len(), 6);
    }
}
