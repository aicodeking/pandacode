//! One-shot, target-bound approvals for PandaOS OS-install runs.
//!
//! A locked install run records, for every native approval request, the structured target it
//! would act on: the chat's locked host and operation plus the whole-disk identity named by the
//! command. The user's Approve is applied only when that record exists, still matches the lock,
//! and has not been used; it is then consumed. Anything else (no target, a mismatched host, a
//! disk write that names no disk or several, a stale or replayed request, or a harness that only
//! offers a lasting grant) is declined instead of approved.
use rusqlite::OptionalExtension;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

/// Event data key carrying the bound target the user is approving.
pub(crate) const INSTALL_DATA: &str = "pandaosInstall";
/// Bounds the replay record; a run holds far fewer approvals.
const CONSUMED_LIMIT: usize = 4096;
/// Bounds the text scanned for a target; approvals are previews, not files.
const SCAN_LIMIT: usize = 256 * 1024;

/// The locked target of an install chat, read from its session row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct InstallTarget {
    pub host: String,
    pub operation: String,
}

impl InstallTarget {
    fn is_complete(&self) -> bool {
        !self.host.trim().is_empty() && super::validate_install_operation(&self.operation).is_ok()
    }
}

/// What one approval is bound to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Binding {
    pub host: String,
    pub operation: String,
    /// The whole-disk identity the command writes, or the one it names when it writes none.
    pub disk: Option<String>,
    /// Whether the command erases, partitions, flashes or reboots into an installer.
    pub destructive: bool,
    pub one_shot: bool,
    #[serde(skip)]
    fingerprint: String,
}

/// Why an install approval is declined rather than applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    MissingTarget,
    MissingDisk,
    AmbiguousDisk,
    HostMismatch,
    LastingOnly,
    Stale,
    Mismatch,
}

impl Refusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::MissingTarget => "PandaOS install approval declined: this install chat has no verified target host and operation. Start the install again from Settings → Connections → PandaOS.",
            Self::MissingDisk => "PandaOS install approval declined: this disk-writing command names no whole-disk device. List the disks, confirm one device, and submit the write naming exactly that device.",
            Self::AmbiguousDisk => "PandaOS install approval declined: this disk-writing command names more than one disk. Submit each destructive operation as a standalone command for exactly one confirmed device.",
            Self::HostMismatch => "PandaOS install approval declined: this destructive command does not target the install chat's locked host.",
            Self::LastingOnly => "PandaOS install approval declined: the harness offered only a lasting \"always allow\" grant. Install chats accept one-time approvals only.",
            Self::Stale => "PandaOS install approval declined: this request is no longer pending or was already answered.",
            Self::Mismatch => "PandaOS install approval declined: the request changed after it was shown, or no longer matches the install chat's target.",
        }
    }
}

/// A locked run's approval records: one binding per shown request, each usable once.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    target: InstallTarget,
    bindings: HashMap<String, Binding>,
    consumed: HashSet<String>,
}

impl Ledger {
    pub(crate) fn new(target: InstallTarget) -> Self {
        Self { target, ..Self::default() }
    }

    /// Records the target of a request about to be shown; a refusal is declined unseen.
    pub(crate) fn bind(&mut self, id: &str, request: &Value, label: &str, lasting_only: bool) -> Result<Binding, Refusal> {
        if lasting_only {
            return Err(Refusal::LastingOnly);
        }
        if !self.target.is_complete() {
            return Err(Refusal::MissingTarget);
        }
        if self.consumed.contains(id) || self.bindings.contains_key(id) {
            return Err(Refusal::Stale);
        }
        let text = scan_text(request, label);
        let class = classify(&text);
        let disks = disk_identities(&text);
        let disk = match (class, disks.len()) {
            (Class::DiskWrite, 0) => return Err(Refusal::MissingDisk),
            (_, 1) => disks.into_iter().next(),
            (Class::DiskWrite, _) => return Err(Refusal::AmbiguousDisk),
            _ => None,
        };
        let destructive = class != Class::Other;
        if destructive && self.target.operation == "install-remote" && super::is_strict_host(&self.target.host)
            && !references_host(&text, &self.target.host)
        {
            return Err(Refusal::HostMismatch);
        }
        let binding = Binding {
            host: self.target.host.clone(),
            operation: self.target.operation.clone(),
            disk,
            destructive,
            one_shot: true,
            fingerprint: fingerprint(request),
        };
        self.bindings.insert(id.to_owned(), binding.clone());
        Ok(binding)
    }

    /// Uses the approval for `id` once. `request` is the still-pending native request.
    pub(crate) fn consume(&mut self, id: &str, request: Option<&Value>) -> Result<Binding, Refusal> {
        if self.consumed.contains(id) {
            return Err(Refusal::Stale);
        }
        let Some(request) = request else {
            self.bindings.remove(id);
            return Err(Refusal::Stale);
        };
        let binding = self.bindings.remove(id).ok_or(Refusal::MissingTarget)?;
        self.remember(id);
        if binding.fingerprint != fingerprint(request)
            || binding.host != self.target.host
            || binding.operation != self.target.operation
        {
            return Err(Refusal::Mismatch);
        }
        Ok(binding)
    }

    /// A declined or withdrawn request can never be approved later.
    pub(crate) fn forget(&mut self, id: &str) {
        if self.bindings.remove(id).is_some() {
            self.remember(id);
        }
    }

    fn remember(&mut self, id: &str) {
        if self.consumed.len() >= CONSUMED_LIMIT {
            self.consumed.clear();
        }
        self.consumed.insert(id.to_owned());
    }
}

/// The locked target of `session_id`, or `None` for an ordinary chat. A locked chat whose row has
/// no usable target still returns one, so every approval in it is declined as `MissingTarget`.
pub(crate) fn install_target(store: &crate::storage::Store, session_id: &str) -> crate::Result<Option<InstallTarget>> {
    if !store.is_pandaos_install_locked(session_id)? {
        return Ok(None);
    }
    let (host, operation) = store
        .db
        .query_row(
            "SELECT pandaos_install_host,pandaos_install_op FROM sessions WHERE id=?1 AND pandaos_install_locked=1",
            [session_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|error| format!("Could not read the PandaOS install target: {error}"))?
        // Locked only by the legacy sidecar: no verified target, so every approval is declined.
        .unwrap_or_default();
    Ok(Some(InstallTarget { host, operation }))
}

/// A locked run launches only on a harness PandaCode can hold to per-command one-time prompts.
pub(crate) fn ensure_prompting_launch(provider: &str, mode: &str) -> crate::Result<()> {
    super::enforce_install_mode_lock(Some(mode), false, || Ok(true))?;
    super::enforce_install_provider_lock(provider, || Ok(true))
}

/// Claude Code `--settings` entries for a locked install run: ask rules outrank every allow rule
/// (user, project or local), and settings hooks cannot pre-approve a tool call.
pub(crate) fn claude_install_settings() -> serde_json::Map<String, Value> {
    let mut settings = serde_json::Map::new();
    settings.insert(
        "permissions".into(),
        serde_json::json!({"ask": ["Bash", "Edit", "Write", "MultiEdit", "NotebookEdit"], "defaultMode": "default"}),
    );
    settings.insert("disableAllHooks".into(), Value::Bool(true));
    settings
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    /// Erases, partitions, formats or flashes a device.
    DiskWrite,
    /// Reboots the target into the installer without writing a disk itself.
    Reboot,
    Other,
}

fn fingerprint(request: &Value) -> String {
    let digest = Sha256::digest(request.to_string().as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The label plus the request's command-shaped fields (Claude input, ACP tool call, Pi params).
fn scan_text(request: &Value, label: &str) -> String {
    let mut text = String::from(label);
    for part in [
        &request["request"]["input"],
        &request["params"]["toolCall"]["rawInput"],
        &request["params"]["toolCall"]["title"],
        &request["params"]["command"],
        &request["params"]["message"],
    ] {
        match part {
            Value::Null => {}
            Value::String(value) => { text.push('\n'); text.push_str(value); }
            other => { text.push('\n'); text.push_str(&other.to_string()); }
        }
        if text.len() > SCAN_LIMIT {
            break;
        }
    }
    let mut end = text.len().min(SCAN_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ';' | '|' | '&' | '(' | ')' | '<' | '>' | ',' | '{' | '}' | '\\'))
        .filter(|word| !word.is_empty())
}

const DISK_WRITERS: &[&str] = &[
    "dd", "panda-install", "wipefs", "sgdisk", "sfdisk", "fdisk", "gdisk", "cfdisk", "parted", "blkdiscard",
    "shred", "mdadm", "cryptsetup", "zpool", "mkswap", "disko", "badblocks", "asr",
];
const DISKUTIL_WRITES: &[&str] = &[
    "erasedisk", "erasevolume", "partitiondisk", "zerodisk", "randomdisk", "secureerase", "reformat", "apfs",
];

fn classify(text: &str) -> Class {
    let lower = text.to_ascii_lowercase();
    let mut reboot = false;
    let mut diskutil = false;
    for word in words(&lower) {
        let name = word.rsplit('/').next().unwrap_or(word);
        if DISK_WRITERS.contains(&name) || name.starts_with("mkfs") || word.starts_with("of=/dev/") {
            return Class::DiskWrite;
        }
        if name == "nvme" && lower.contains("format") {
            return Class::DiskWrite;
        }
        diskutil |= name == "diskutil";
        if diskutil && DISKUTIL_WRITES.contains(&name) {
            return Class::DiskWrite;
        }
        reboot |= name == "kexec";
    }
    if redirects_to_device(&lower) {
        return Class::DiskWrite;
    }
    if reboot { Class::Reboot } else { Class::Other }
}

/// `> /dev/sdX` or `tee /dev/sdX` writes the device directly.
fn redirects_to_device(lower: &str) -> bool {
    let after = |marker: &str| {
        lower.match_indices(marker).any(|(at, _)| {
            let rest = lower[at + marker.len()..].trim_start();
            rest.starts_with("/dev/") && device(rest).is_some()
        })
    };
    after(">") || after("tee ")
}

const NOT_DISKS: &[&str] = &[
    "null", "zero", "full", "random", "urandom", "stdin", "stdout", "stderr", "tty", "console", "ptmx", "kvm", "shm",
    "mqueue", "net", "fuse", "log",
];

/// The device at the start of `text` (which begins with `/dev/`), as a whole-disk identity.
fn device(text: &str) -> Option<String> {
    let name: String = text["/dev/".len()..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '+'))
        .collect();
    let name = name.trim_end_matches(['.', ':', '/']);
    let first = name.split('/').next().unwrap_or(name);
    if name.is_empty() || NOT_DISKS.contains(&first) || first.starts_with("tty") || first.starts_with("pts") || first == "fd" {
        return None;
    }
    Some(format!("/dev/{}", whole_disk(name)))
}

fn strip_digits(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// Maps a partition or raw-device path to its whole-disk identity.
fn whole_disk(name: &str) -> String {
    if let Some(stable) = name.strip_prefix("disk/") {
        let id = stable.rsplit_once("-part").filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map_or(stable, |(id, _)| id);
        return format!("disk/{id}");
    }
    let mac = name.strip_prefix('r').filter(|rest| rest.starts_with("disk")).unwrap_or(name);
    if let Some(number) = mac.strip_prefix("disk") {
        let whole: String = number.chars().take_while(char::is_ascii_digit).collect();
        if !whole.is_empty() {
            return format!("disk{whole}");
        }
    }
    for prefix in ["nvme", "mmcblk", "loop", "nbd"] {
        if name.starts_with(prefix) {
            if let Some((disk, part)) = name.rsplit_once('p') {
                if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && disk.ends_with(|c: char| c.is_ascii_digit()) && disk.len() > prefix.len() {
                    return disk.to_owned();
                }
            }
            return name.to_owned();
        }
    }
    for prefix in ["sd", "vd", "xvd", "hd"] {
        if name.starts_with(prefix) && name.len() > prefix.len() {
            return strip_digits(name).to_owned();
        }
    }
    name.to_owned()
}

/// Every distinct whole-disk identity the text names, in first-seen order.
fn disk_identities(text: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for (at, _) in text.match_indices("/dev/") {
        if let Some(disk) = device(&text[at..]) {
            if !seen.contains(&disk) {
                seen.push(disk);
            }
        }
    }
    seen
}

/// Whether the command runs on the locked host. Shell comments never count (`… # host`). When it
/// calls `ssh`, `sftp`, `scp` or `rsync`, every such call must be aimed at the host (the `ssh`
/// destination argument, or each `[user@]host:path` of a copy); otherwise a word of it must name
/// the host: bare, `user@host`, `[host]`, or `host:path`.
fn references_host(text: &str, host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    let text = strip_comments(text);
    let names_host = |word: &str| host_of(word).eq_ignore_ascii_case(&host);
    let mut remote_calls = 0;
    for segment in text.split([';', '|', '&', '\n', '(', ')', '`']) {
        let tokens: Vec<&str> = words(segment).collect();
        for (at, token) in tokens.iter().enumerate() {
            let program = token.rsplit('/').next().unwrap_or(token).to_ascii_lowercase();
            let targets = match program.as_str() {
                "ssh" | "sftp" => ssh_destination(&tokens[at + 1..]).into_iter().collect::<Vec<_>>(),
                "scp" | "rsync" => tokens[at + 1..].iter().copied().filter(|arg| !arg.starts_with('-') && copy_remote(arg)).collect(),
                _ => continue,
            };
            remote_calls += 1;
            if targets.is_empty() || !targets.iter().all(|target| names_host(target)) {
                return false;
            }
        }
    }
    remote_calls > 0 || words(&text).any(names_host)
}

/// `ssh` options that take a value (`-p 22`, or attached as `-p22`); case matters (`-s` takes none, `-S` does).
const SSH_VALUE_OPTIONS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// The first argument of `ssh` that is not an option or an option's value: the destination.
fn ssh_destination<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        if arg == "--" {
            return args.next();
        }
        let Some(flags) = arg.strip_prefix('-') else { return Some(arg) };
        // `-tp 22`: the last flag takes the next argument; `-p22` carries its own.
        if let Some((at, _)) = flags.char_indices().find(|(_, flag)| SSH_VALUE_OPTIONS.contains(*flag)) {
            if at + 1 == flags.len() {
                args.next();
            }
        }
    }
    None
}

/// A copy argument that names a remote side: `[user@]host:path`, with no `/` before the colon.
fn copy_remote(arg: &str) -> bool {
    arg.split_once(':').is_some_and(|(before, _)| !before.is_empty() && !before.contains('/'))
}

/// The host a word names: `ssh://user@host:port`, `user@host`, `[host]:port`, `host:path` or `host`.
fn host_of(word: &str) -> &str {
    let word = word.strip_prefix("ssh://").unwrap_or(word);
    let word = word.rsplit_once('@').map_or(word, |(_, after)| after);
    let word = word.trim_start_matches('[');
    let bare = word.split_once(']').map_or(word, |(inside, _)| inside);
    if bare.matches(':').count() == 1 { bare.split(':').next().unwrap_or(bare) } else { bare }
}

/// Drops shell comments: from a `#` that starts a word to the end of its line. JSON-escaped line
/// breaks (`\n` inside a tool's raw input) count as line breaks.
fn strip_comments(text: &str) -> String {
    let text = text.replace("\\n", "\n");
    text.lines()
        .map(|line| {
            let mut starts_word = true;
            for (at, c) in line.char_indices() {
                if c == '#' && starts_word {
                    return &line[..at];
                }
                starts_word = c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | '"' | '\'' | '`');
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "pandaos_consent_tests.rs"]
mod tests;
