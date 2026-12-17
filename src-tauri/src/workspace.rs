use serde::Serialize;
mod file_search;
mod repo_engine;
mod text_search;
mod explorer;
pub use explorer::{file_stamp, manage_entry, openable_file, write_file};
pub(crate) use explorer::is_symlink_or_reparse;
pub use file_search::search_files;
pub use text_search::{search_text, search_text_for_phone, TextSearchResult};
/// Build output and version-control folders that no listing should walk into.
pub(crate) fn excluded_entry(name: &str, directory: bool) -> bool {
    file_search::excluded(std::ffi::OsStr::new(name), directory)
}
use std::{
    collections::{BinaryHeap, HashMap},
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{mpsc, Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

const FILE_LIMIT: usize = 128 * 1024;
const DIFF_LIMIT: usize = 256 * 1024;
const STATUS_LIMIT: usize = 1024 * 1024;
const FILE_COUNT_LIMIT: usize = 5000;
/// Most changed files a whole-checkout action (`git.stage {all}`) lists and moves, in
/// [`PATHSPEC_CHUNK_BYTES`] runs; the status it reads may be up to [`ALL_STATUS_LIMIT`].
const ALL_FILE_COUNT_LIMIT: usize = 50_000;
const ALL_STATUS_LIMIT: usize = 16 * 1024 * 1024;
const TRUNCATED: &str = "\n\n[Preview truncated at 256 KiB]\n";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFile {
    pub path: String,
    pub index: String,
    pub working: String,
    /// The source of a rename or copy (`R`/`C`): the path the change came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatus {
    pub branch: String,
    pub files: Vec<GitFile>,
    pub is_repo: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug)]
enum PathError {
    Rejected(&'static str),
    Io(std::io::Error),
}
impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(message) => f.write_str(message),
            Self::Io(error) => error.fmt(f),
        }
    }
}

pub(super) const DESIGN_DOC_SYMLINK: &str =
    "Cannot access DESIGN.md through a symbolic link; open DESIGN.md directly.";

/// Normalize a checkout-relative path to canonical slash-joined `Component::Normal`
/// segments: converts `\` to `/`, strips `.` and repeated `/`, and rejects empty paths,
/// `..`, root/prefix components, `.git` components, NUL bytes, or paths exceeding 4,096 bytes.
pub(crate) fn normalize_relative_path(value: &str) -> Result<String, &'static str> {
    if value.is_empty() || value.len() > 4096 || value.contains('\0') {
        return Err("Invalid project path");
    }
    let normalized = value.replace('\\', "/");
    let mut segments = Vec::new();
    for part in Path::new(&normalized).components() {
        match part {
            Component::Normal(name) => {
                let name = name.to_str().ok_or("Invalid project path")?;
                if name.eq_ignore_ascii_case(".git") {
                    return Err("Path must stay inside the project");
                }
                segments.push(name);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Path must stay inside the project");
            }
        }
    }
    if segments.is_empty() {
        return Err("Invalid project path");
    }
    Ok(segments.join("/"))
}

fn normalize_relative_paths(paths: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = std::collections::HashSet::with_capacity(paths.len());
    let mut normalized = Vec::with_capacity(paths.len());
    for path in paths {
        let path = normalize_relative_path(&path)?;
        if seen.insert(path.clone()) {
            normalized.push(path);
        }
    }
    Ok(normalized)
}

/// Defense-in-depth guard: refuse any path traversing a symbolic link or Windows reparse point
/// (ancestor directory or leaf) inside `root` whose canonical target is the checkout-root
/// `DESIGN.md`, so raw file reads/writes cannot bypass Design Studio's `DESIGN.md` handling.
pub(super) fn refuse_design_doc_symlink(root: &Path, target: &Path) -> Result<(), String> {
    let mut has_symlink = false;
    if let Ok(rel) = target.strip_prefix(root) {
        let mut cursor = root.to_path_buf();
        for component in rel.components() {
            let Component::Normal(segment) = component else {
                continue;
            };
            cursor.push(segment);
            match fs::symlink_metadata(&cursor) {
                Ok(meta) if is_symlink_or_reparse(&meta) => {
                    has_symlink = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => return Ok(()),
            }
        }
    } else {
        let mut cursor = target;
        while cursor != root {
            match fs::symlink_metadata(cursor) {
                Ok(meta) if is_symlink_or_reparse(&meta) => {
                    has_symlink = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => return Ok(()),
            }
            let Some(parent) = cursor.parent() else {
                break;
            };
            cursor = parent;
        }
    }
    if !has_symlink {
        return Ok(());
    }
    let Ok(design_doc) = fs::canonicalize(root.join(crate::design::DESIGN_DOC_FILE)) else {
        return Ok(());
    };
    let Ok(resolved) = fs::canonicalize(target) else {
        return Ok(());
    };
    if resolved == design_doc {
        return Err(DESIGN_DOC_SYMLINK.into());
    }
    Ok(())
}

fn scoped_path(root: &Path, value: &str) -> Result<PathBuf, String> {
    resolve_scoped_path(root, value).map_err(|e| e.to_string())
}

/// Resolve a relative project path, checking existing ancestors even for deleted files.
fn resolve_scoped_path(root: &Path, value: &str) -> Result<PathBuf, PathError> {
    if value.is_empty() || value.len() > 4096 || value.contains('\0') {
        return Err(PathError::Rejected("Invalid project path"));
    }
    let relative = Path::new(value);
    let mut normalized = PathBuf::new();
    for part in relative.components() {
        match part {
            Component::Normal(name)
                if !name
                    .to_str()
                    .is_some_and(|segment| segment.eq_ignore_ascii_case(".git")) =>
            {
                normalized.push(name);
            }
            Component::CurDir => {}
            _ => return Err(PathError::Rejected("Path must stay inside the project")),
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(PathError::Rejected("Invalid project path"));
    }
    let candidate = root.join(&normalized);
    let mut ancestor = candidate.as_path();
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let resolved = fs::canonicalize(ancestor).map_err(PathError::Io)?;
                if !resolved.starts_with(root) {
                    return Err(PathError::Rejected("Symlink points outside the project"));
                }
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor
                    .parent()
                    .ok_or(PathError::Rejected("Invalid project path"))?;
            }
            Err(e) => return Err(PathError::Io(e)),
        }
    }
    Ok(candidate)
}

/// Resolve an agent- or user-supplied path onto one of a task's folders
/// (storage::RepoFolder as Store::workspace_folders builds it). Relative input
/// means the primary folder, resolved exactly as scoped_path does for a
/// single-folder task. Absolute input joins the one folder that contains it —
/// the longest matching path wins for nested folders — and must stay inside it
/// after symlinks resolve, judged against that folder alone.
pub fn resolve_in_folders(
    folders: &[crate::storage::RepoFolder],
    input: &str,
) -> Result<(usize, PathBuf), String> {
    if !Path::new(input).is_absolute() {
        let primary = folders
            .iter()
            .position(|folder| folder.is_primary)
            .or_else(|| (!folders.is_empty()).then_some(0))
            .ok_or_else(|| "This task has no folders.".to_string())?;
        return scoped_path(&folders[primary].path, input).map(|path| (primary, path));
    }
    let candidate = Path::new(input);
    let mut best: Option<(usize, &PathBuf)> = None;
    for (index, folder) in folders.iter().enumerate() {
        let Ok(relative) = candidate.strip_prefix(&folder.path) else {
            continue;
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        if best.is_none_or(|(_, path)| folder.path.as_os_str().len() > path.as_os_str().len()) {
            best = Some((index, &folder.path));
        }
    }
    let Some((index, root)) = best else {
        let named = folders
            .iter()
            .map(|folder| folder.path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Path is outside this task's folders: {named}"));
    };
    for part in candidate.components() {
        match part {
            Component::Normal(name) if name != ".git" => {}
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => {}
            _ => return Err("Path must stay inside the project".into()),
        }
    }
    let mut ancestor = candidate;
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let resolved = fs::canonicalize(ancestor).map_err(|e| e.to_string())?;
                if !resolved.starts_with(root) {
                    return Err("Symlink points outside the folder".into());
                }
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| "Invalid project path".to_string())?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok((index, candidate.to_path_buf()))
}

#[derive(Default)]
pub(crate) struct Capture {
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
}
/// Why a bounded run ended without its own exit status, with what the process printed
/// before it was stopped (empty when it never started or its streams did not close).
pub(crate) struct Stopped {
    pub(crate) message: String,
    pub(crate) stdout: Capture,
    pub(crate) stderr: Capture,
}
impl From<String> for Stopped {
    fn from(message: String) -> Self {
        Stopped { message, stdout: Capture::default(), stderr: Capture::default() }
    }
}
impl From<Stopped> for String {
    fn from(stopped: Stopped) -> Self {
        stopped.message
    }
}
pub(crate) struct GitOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Capture,
    pub(crate) stderr: Capture,
}

fn capture(
    mut pipe: impl Read + Send + 'static,
    limit: usize,
) -> mpsc::Receiver<Result<Capture, String>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let result = (|| {
            let mut bytes = Vec::with_capacity(limit.min(8192));
            let mut buffer = [0; 8192];
            let mut truncated = false;
            loop {
                let size = pipe.read(&mut buffer).map_err(|e| e.to_string())?;
                if size == 0 {
                    break;
                }
                let keep = size.min(limit.saturating_sub(bytes.len()));
                bytes.extend_from_slice(&buffer[..keep]);
                truncated |= keep < size;
            }
            Ok(Capture { bytes, truncated })
        })();
        let _ = sender.send(result);
    });
    receiver
}

/// Drain both pipes while retaining fixed byte budgets. Git inspection never invokes
/// external diff, fsmonitor, or repository hooks; explicit commits retain normal hooks.
fn run_git(root: &Path, args: &[&str], limit: usize, commit: bool) -> Result<GitOutput, String> {
    run_git_bounded(
        root,
        args,
        limit,
        commit,
        Duration::from_secs(if commit { 120 } else { 30 }),
    )
}
/// Whether an explicit commit, merge or push runs the repository's hooks. Desktop actions
/// run them; PandaConnect phones skip them while "Full access for remote tasks" is off, since
/// a hook is any program the checkout names (docs/remote-access.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hooks {
    Run,
    Skip,
}

/// Who asked for a Git operation. Every Git helper a PandaConnect method can reach takes one,
/// so a phone call can never fall through to the desktop's trust by omission
/// (docs/remote-access.md, Round-9 gates): `Desktop` keeps the desktop's behaviour, a phone with
/// "Full access for remote tasks" on is treated as the desktop, and a phone with it off gets a
/// closed [`Gate`] (the checkout's own config refused or neutralised, no lazy fetch, credential
/// helper, askpass, hooks, auto maintenance or submodules).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Desktop,
    Phone { full_access: bool },
}

impl Trust {
    pub fn phone(full_access: bool) -> Self {
        Trust::Phone { full_access }
    }

    /// Whether the checkout's own config is untrusted: a phone with the switch off.
    pub fn untrusted(self) -> bool {
        self == Trust::Phone { full_access: false }
    }

    /// Whether an explicit commit, merge or push runs the repository's hooks.
    pub fn hooks(self) -> Hooks {
        if self.untrusted() { Hooks::Skip } else { Hooks::Run }
    }
}

/// How every Git call of one operation runs, decided once from its [`Trust`] before the first
/// call. Built only by [`Gate::read`] and [`Gate::change`], so an operation cannot reach
/// [`run_git_with`] without having decided.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Gate {
    /// The desktop's call (or a Full-access phone's): the checkout's config as the desktop reads it.
    Open,
    /// A phone with the switch off: these options before every subcommand, plus
    /// [`UNTRUSTED_ENV`], [`UNTRUSTED_ARGS`] and [`MAINTENANCE_OFF`].
    Closed(Vec<String>),
}

impl Gate {
    /// For an operation that only reads: [`untrusted_inspection_args`] (refuses a config that
    /// could run a program or reach the network while reading; switches its filters off).
    fn read(root: &Path, trust: Trust) -> Result<Gate, String> {
        if !trust.untrusted() {
            return Ok(Gate::Open);
        }
        untrusted_inspection_args(root).map(Gate::Closed)
    }

    /// For an operation that changes the checkout: [`refuse_untrusted_programs`] first (every
    /// local config key on the allowlist, no submodules), then submodules skipped.
    /// `action` names what the phone asked for in the refusal ("stage files", "push"…).
    fn change(root: &Path, trust: Trust, action: &str) -> Result<Gate, String> {
        if !trust.untrusted() {
            return Ok(Gate::Open);
        }
        refuse_untrusted_programs_for(root, trust, action)?;
        Ok(Gate::Closed(skip_submodule_args().into_iter().map(String::from).collect()))
    }

    /// The prefix options of a closed gate.
    fn prefix(&self) -> Option<&[String]> {
        match self {
            Gate::Open => None,
            Gate::Closed(prefix) => Some(prefix),
        }
    }

    /// One Git call (hooks never run here) under this gate.
    fn run(&self, root: &Path, args: &[&str], limit: usize, timeout: Duration) -> Result<GitOutput, String> {
        match self {
            Gate::Open => run_git_with(root, args, limit, false, Untrusted::No, timeout),
            Gate::Closed(prefix) => {
                let mut all: Vec<&str> = prefix.iter().map(String::as_str).collect();
                all.extend_from_slice(args);
                run_git_with(root, &all, limit, false, Untrusted::Local, timeout)
            }
        }
    }

    /// [`Gate::run`] with the short inspection deadline.
    fn git(&self, root: &Path, args: &[&str], limit: usize) -> Result<GitOutput, String> {
        self.run(root, args, limit, Duration::from_secs(30))
    }

    /// `subcommand` with `--ignore-submodules=all` after its name when the gate is closed.
    fn status_args<'a>(&self, subcommand: &[&'a str]) -> Vec<&'a str> {
        let mut args = subcommand[..1].to_vec();
        if matches!(self, Gate::Closed(_)) {
            args.push("--ignore-submodules=all");
        }
        args.extend_from_slice(&subcommand[1..]);
        args
    }
}

/// Transport rules for every Git call that skips hooks: only Git's own transports, never a
/// remote helper (`<scheme>::`, unknown URL schemes) or `ext::`, whatever the repository's
/// `protocol.*` or `url.*.insteadOf` say (command-line `-c` outranks every config file). Never
/// a local-path or `file://` remote either: `git-receive-pack` on the other side clears
/// `GIT_CONFIG_PARAMETERS`, so a push there would run the target repository's own hooks.
const SKIP_HOOKS_PROTOCOLS: [&str; 7] = [
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.http.allow=always",
    "protocol.ssh.allow=always",
    "protocol.git.allow=always",
    "protocol.file.allow=never",
    "protocol.ext.allow=never",
];

/// Submodule rules for every phone Git call with hooks skipped: a submodule carries its own
/// config (`.git/modules/<x>/config`, filters included) that the top-level allowlist never
/// sees, so Git must not look inside one.
const SKIP_SUBMODULES: [&str; 5] = [
    "diff.ignoreSubmodules=all",
    "status.submoduleSummary=false",
    "submodule.recurse=false",
    "push.recurseSubmodules=no",
    "fetch.recurseSubmodules=false",
];

/// [`SKIP_SUBMODULES`] as `-c` pairs.
fn skip_submodule_args() -> Vec<&'static str> {
    SKIP_SUBMODULES.iter().flat_map(|rule| ["-c", rule]).collect()
}

/// The options before every Git subcommand: no pager, fsmonitor or colour, and with `hooks`
/// false `core.hooksPath=/dev/null` plus [`SKIP_HOOKS_PROTOCOLS`], so no repository hook,
/// remote helper or `ext::` command can run.
fn git_global_args(hooks: bool) -> Vec<&'static str> {
    let mut args = vec!["--no-pager", "--literal-pathspecs", "-c", "core.fsmonitor=false", "-c", "color.ui=false"];
    if !hooks {
        args.extend(["-c", "core.hooksPath=/dev/null"]);
        for rule in SKIP_HOOKS_PROTOCOLS {
            args.extend(["-c", rule]);
        }
    }
    args
}

/// Network URL schemes Git serves itself, with no remote helper (`file://` is local).
const PLAIN_SCHEMES: [&str; 6] = ["https", "http", "ssh", "git", "git+ssh", "ssh+git"];

/// Whether a remote URL reaches another machine through Git's own transports: a plain-scheme
/// URL or scp-like `host:path`. Never a local path or `file://` (the target repository's
/// receive hooks would run), `<helper>::<address>`, `ext::`, an unknown scheme (a
/// `git-remote-<scheme>` helper) or a value that starts like an option.
fn plain_remote_url(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || value.starts_with('-') {
        return false;
    }
    match value.split_once("://") {
        Some((scheme, _)) => PLAIN_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()),
        None => scp_like_url(value),
    }
}

/// `host:path` as Git reads it: a colon before any slash, with a host longer than one letter
/// (`C:` is a Windows drive). Anything else is a local path.
fn scp_like_url(value: &str) -> bool {
    if value.contains("::") {
        return false;
    }
    let Some((host, _)) = value.split_once(':') else { return false };
    host.len() > 1 && !host.contains(['/', '\\'])
}

/// Whether `branch.*.remote`/`pushRemote` names a remote (resolved through `remote.*.url`,
/// which the allowlist checks itself) or holds a plain network URL. `.` (this repository) and
/// anything path-like refuse: Git would push into a local repository.
fn plain_remote_name(value: &str) -> bool {
    let value = value.trim();
    if value.contains(':') {
        return plain_remote_url(value);
    }
    !value.is_empty() && !value.starts_with(['-', '.']) && !value.contains(['/', '\\'])
}

/// Whether a repository-local config entry is one PandaCode knows runs no program, so a phone
/// may use Git on the checkout with hooks skipped. An allowlist: anything else (filters, diff
/// and merge drivers, signing programs, `url.*.insteadOf`, `protocol.*`, `core.sshCommand`,
/// `core.alternateRefsCommand`, includes, credential helpers, keys Git adds later…) refuses.
/// `core.hooksPath` and `core.fsmonitor` are allowed because every hooks-skipped call
/// overrides both on the command line ([`git_global_args`]).
fn config_entry_is_inert(key: &str, value: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let Some((section, rest)) = key.split_once('.') else { return false };
    let (sub, name) = match rest.rsplit_once('.') {
        Some((sub, name)) => (Some(sub), name),
        None => (None, rest),
    };
    let flag = || matches!(value.trim().to_ascii_lowercase().as_str(), "" | "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0");
    match (section, sub.is_some(), name) {
        (
            "core",
            false,
            "repositoryformatversion" | "filemode" | "bare" | "logallrefupdates" | "ignorecase" | "precomposeunicode" | "symlinks"
            | "autocrlf" | "eol" | "safecrlf" | "sparsecheckout" | "sparsecheckoutcone" | "hookspath" | "untrackedcache"
            | "checkstat" | "trustctime" | "quotepath",
        ) => true,
        ("core", false, "fsmonitor") => flag(),
        ("remote", true, "url" | "pushurl") | ("submodule", true, "url") => plain_remote_url(value),
        ("branch", true, "remote" | "pushremote") => plain_remote_name(value),
        (
            "remote",
            true,
            "fetch" | "push" | "tagopt" | "prune" | "prunetags" | "mirror" | "promisor" | "partialclonefilter" | "skipdefaultupdate" | "skipfetchall",
        ) => true,
        ("branch", true, "merge" | "rebase" | "description") => true,
        ("submodule", _, "active") => true,
        ("user", false, "name" | "email") => true,
        ("pull", false, "rebase" | "ff") => true,
        ("push", false, "default" | "autosetupremote") => true,
        ("init", false, "defaultbranch") => true,
        ("extensions", false, "worktreeconfig" | "objectformat" | "refstorage" | "partialclone") => true,
        ("fetch", false, "prune" | "prunetags") => true,
        // Thresholds and expiry times only: `gc.recentObjectsHook` is a shell command, and any
        // other gc key Git adds later refuses until it is vetted here.
        (
            "gc",
            false,
            "auto" | "autopacklimit" | "autodetach" | "reflogexpire" | "reflogexpireunreachable" | "pruneexpire" | "worktreepruneexpire"
            | "packrefs" | "aggressivewindow" | "aggressivedepth" | "bigpackthreshold" | "logexpiry",
        ) => true,
        ("gc", true, "reflogexpire" | "reflogexpireunreachable") => true,
        // Signing uses the user's own (global) gpg settings; a local gpg.* key refuses.
        ("commit", false, "gpgsign") => flag(),
        // Written by `git lfs install`; the LFS filter itself lives in the user's global config.
        ("lfs", false, "repositoryformatversion") | ("lfs", true, "access") => true,
        _ => false,
    }
}

/// The keys PandaCode cannot vouch for among `git config --null --list` output (`key\nvalue\0`).
fn program_config_keys(listing: &[u8]) -> Vec<String> {
    let mut keys: Vec<String> = String::from_utf8_lossy(listing)
        .split('\0')
        .filter_map(|entry| {
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            (!key.is_empty() && !config_entry_is_inert(key, value)).then(|| key.to_string())
        })
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// The checkout's own config entries (repository and worktree files; includes are not
/// followed, and any `include.*` key refuses anyway), as `git config --null --list` bytes.
fn local_config_listings(root: &Path) -> Result<Vec<Vec<u8>>, String> {
    const LIMIT: usize = 256 * 1024;
    let mut listings = Vec::new();
    for scope in ["--local", "--worktree"] {
        let output = run_git(root, &["config", scope, "--null", "--list"], LIMIT, false)?;
        // --worktree fails without extensions.worktreeConfig in a linked worktree: nothing to read.
        // --local exits 1 with no entries only when the file is empty or missing.
        if !output.status.success() {
            if scope == "--local" && !output.stdout.bytes.is_empty() {
                return Err("Could not read this repository's git config.".into());
            }
            continue;
        }
        if output.stdout.truncated {
            return Err("This repository's git config is too large to check; turn on Full access for remote tasks on this computer to use Git from the phone.".into());
        }
        listings.push(output.stdout.bytes);
    }
    Ok(listings)
}

/// Refuse a phone's Git call while hooks are skipped unless every entry of the checkout's own
/// config (repository and worktree files; the user's global config is trusted) is on the
/// [`config_entry_is_inert`] allowlist: skipping hooks would otherwise still run
/// `filter.*.clean`, `diff.*.textconv`, `gpg.program`, a rewritten `ext::` URL…
#[cfg_attr(not(test), allow(dead_code))] // kept for tests; callers use the *_for variants
pub fn refuse_repo_config_programs(root: &Path) -> Result<(), String> {
    refuse_repo_config_programs_for(root, GIT_ACTION)
}

/// What a refusal says the phone was trying to do when its caller does not name the action.
pub const GIT_ACTION: &str = "use Git on this checkout";

/// [`refuse_repo_config_programs`] whose refusal names `action` ("commit", "stage files"…).
pub fn refuse_repo_config_programs_for(root: &Path, action: &str) -> Result<(), String> {
    let mut keys: Vec<String> = local_config_listings(root)?.iter().flat_map(|listing| program_config_keys(listing)).collect();
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        return Ok(());
    }
    Err(format!(
        "This repository's git config runs programs ({}); turn on Full access for remote tasks on this computer to {action} from the phone.",
        keys.join(", ")
    ))
}

/// The options a phone's read-only Git call (status, diff) puts before its subcommand while
/// hooks are skipped: every filter the checkout's own config defines switched off on the
/// command line (`-c filter.<x>.clean=` …, `required=false`) and [`SKIP_SUBMODULES`], since a
/// status refresh may run clean filters and recurse into submodules with their own config.
/// Refuses a config that includes other files: their filters are not in the local listing.
fn untrusted_inspection_args(root: &Path) -> Result<Vec<String>, String> {
    let listings = local_config_listings(root)?;
    let entries: Vec<String> = listings.iter().flat_map(|listing| String::from_utf8_lossy(listing).split('\0').map(str::to_owned).collect::<Vec<_>>()).collect();
    if entries.iter().any(|entry| config_entry_includes(entry)) {
        return Err(INCLUDES_REFUSED.into());
    }
    if entries.iter().any(|entry| config_entry_moves_worktree(entry)) {
        return Err(WORKTREE_REFUSED.into());
    }
    let mut risky: Vec<String> = entries.iter().filter_map(|entry| network_program_key(entry)).collect();
    if !risky.is_empty() {
        risky.sort();
        risky.dedup();
        return Err(format!(
            "This repository's git config can run programs or fetch from the network while reading it ({}); turn on Full access for remote tasks on this computer to see its changes from the phone.",
            risky.join(", ")
        ));
    }
    let mut names: Vec<String> = entries.iter().filter_map(|entry| filter_name(entry)).collect();
    names.sort();
    names.dedup();
    let mut args: Vec<String> = Vec::new();
    for name in &names {
        if name.contains('=') || name.contains('\n') {
            return Err("This repository's git config defines a filter PandaCode cannot switch off; turn on Full access for remote tasks on this computer to see its changes from the phone.".into());
        }
        for (option, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            args.extend(["-c".to_string(), format!("filter.{name}.{option}={value}")]);
        }
    }
    args.extend(skip_submodule_args().into_iter().map(String::from));
    Ok(args)
}

/// The key of a `key\nvalue` entry that would let a read-only inspection run a program or
/// reach the network: `core.sshCommand`, `core.askPass`, any `credential.*`, and a partial
/// clone (`extensions.partialClone`, a true `remote.*.promisor`), whose missing blobs Git
/// fetches lazily. `promisor=false` and an empty `partialClone` are inert.
fn network_program_key(entry: &str) -> Option<String> {
    let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
    let lower = key.to_ascii_lowercase();
    let value = value.trim().to_ascii_lowercase();
    let falsy = matches!(value.as_str(), "false" | "no" | "off" | "0");
    let risky = match lower.as_str() {
        "core.sshcommand" | "core.askpass" => true,
        "extensions.partialclone" => !value.is_empty(),
        _ if lower.starts_with("credential.") => true,
        _ if lower.starts_with("remote.") && lower.ends_with(".promisor") => !falsy,
        _ => false,
    };
    risky.then_some(lower)
}

const INCLUDES_REFUSED: &str = "This repository's git config includes other config files; turn on Full access for remote tasks on this computer to see its changes from the phone.";

const WORKTREE_REFUSED: &str = "This repository's git config points its working tree outside the project (core.worktree); turn on Full access for remote tasks on this computer to see its changes from the phone.";

/// Whether a `key\nvalue` config entry moves the working tree status and diff read
/// (`core.worktree`): a phone could otherwise read files outside the project. The change
/// allowlist ([`config_entry_is_inert`]) never vouches for it either.
fn config_entry_moves_worktree(entry: &str) -> bool {
    entry.split_once('\n').map_or(entry, |(key, _)| key).eq_ignore_ascii_case("core.worktree")
}

/// Whether a `key\nvalue` config entry is an `include.*` or `includeIf.*` directive.
fn config_entry_includes(entry: &str) -> bool {
    let key = entry.split_once('\n').map_or(entry, |(key, _)| key).to_ascii_lowercase();
    key.starts_with("include.") || key.starts_with("includeif.")
}


/// The prefix options and subcommand arguments of one inspection call; `untrusted` adds the
/// prefix and `--ignore-submodules=all` after the subcommand.
fn inspection_args<'a>(untrusted: Option<&'a [String]>, subcommand: &[&'a str]) -> Vec<&'a str> {
    let mut args: Vec<&str> = untrusted.map(|prefix| prefix.iter().map(String::as_str).collect()).unwrap_or_default();
    args.extend_from_slice(&subcommand[..1]);
    if untrusted.is_some() {
        args.push("--ignore-submodules=all");
    }
    args.extend_from_slice(&subcommand[1..]);
    args
}

/// The filter name of a `filter.<name>.<key>` entry in `key\nvalue` form.
fn filter_name(entry: &str) -> Option<String> {
    let key = entry.split_once('\n').map_or(entry, |(key, _)| key);
    key.get(..7).filter(|head| head.eq_ignore_ascii_case("filter."))?;
    let (name, _) = key[7..].rsplit_once('.')?;
    (!name.is_empty()).then(|| name.to_string())
}

/// [`refuse_repo_config_programs`] and [`refuse_submodules`] for an untrusted phone; nothing
/// for the desktop or a Full-access phone.
pub fn refuse_untrusted_programs(root: &Path, trust: Trust) -> Result<(), String> {
    refuse_untrusted_programs_for(root, trust, GIT_ACTION)
}

/// [`refuse_untrusted_programs`] whose refusal names `action` ("start a task", "push"…).
pub fn refuse_untrusted_programs_for(root: &Path, trust: Trust, action: &str) -> Result<(), String> {
    if trust.untrusted() {
        refuse_repo_config_programs_for(root, action).and_then(|()| refuse_submodules_for(root, action))
    } else {
        Ok(())
    }
}

/// Refuse a phone's commit, push, merge or worktree while hooks are skipped when the checkout
/// has submodules (`.gitmodules`, or a `modules` folder in its Git directory): each carries
/// its own config, which the top-level allowlist cannot vouch for.
#[cfg_attr(any(not(test), not(unix)), allow(dead_code))] // only a Unix test calls it; callers use the *_for variants
pub fn refuse_submodules(root: &Path) -> Result<(), String> {
    refuse_submodules_for(root, "change it")
}

/// [`refuse_submodules`] whose refusal names `action`.
fn refuse_submodules_for(root: &Path, action: &str) -> Result<(), String> {
    let mut found = root.join(".gitmodules").exists() || root.join(".git").join("modules").exists();
    if !found {
        let output = checked(run_git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            8192,
            false,
        )?)?;
        let common = String::from_utf8_lossy(&output.bytes).trim_end_matches(['\n', '\r']).to_string();
        found = !common.is_empty() && root.join(common).join("modules").exists();
    }
    if found {
        return Err(format!("This repository has submodules, which carry their own git config; turn on Full access for remote tasks on this computer to {action} from the phone."));
    }
    Ok(())
}

/// A Git call that changes history: hooks as `hooks` says, with the long commit deadline.
/// Skipped hooks also keep Git out of submodules ([`SKIP_SUBMODULES`]).
fn run_git_changing(root: &Path, args: &[&str], limit: usize, hooks: Hooks) -> Result<GitOutput, String> {
    run_git_with(root, &with_skipped_submodules(args, hooks), limit, hooks == Hooks::Run, untrusted_for(hooks, Untrusted::Local), Duration::from_secs(120))
}

/// `level` for a hooks-skipped call, nothing extra when hooks run (the desktop).
fn untrusted_for(hooks: Hooks, level: Untrusted) -> Untrusted {
    if hooks == Hooks::Skip { level } else { Untrusted::No }
}

/// A read-only call with `untrusted` set when it carries [`inspection_args`]' prefix.
fn run_git_inspecting(root: &Path, args: &[&str], limit: usize, untrusted: bool) -> Result<GitOutput, String> {
    let level = if untrusted { Untrusted::Local } else { Untrusted::No };
    run_git_with(root, args, limit, false, level, Duration::from_secs(30))
}

/// A read-only Git call outside status and diff (upstream, ahead/behind) through
/// [`Gate::read`]: hooks always skipped, and for an untrusted phone the
/// [`untrusted_inspection_args`] prefix (refusing a config that could run a program) with
/// [`UNTRUSTED_ENV`]/[`UNTRUSTED_ARGS`].
pub(crate) fn git_inspect(root: &Path, args: &[&str], limit: usize, timeout: Duration, trust: Trust) -> Result<GitOutput, String> {
    Gate::read(root, trust)?.run(root, args, limit, timeout)
}

/// A Git call of a PandaConnect start (`task.start`, `github.startTask`) that may change the
/// checkout or reach origin: `fetch`, `switch`, `merge --ff-only`, `reset --hard` and their
/// lookups. The desktop and a Full-access phone run plain Git as the desktop does; an
/// untrusted phone's goes through [`Gate::change`] (refused when the checkout's config could
/// run a program, submodules skipped, hooks, lazy fetch and auto maintenance off). `network`
/// keeps the user's own (global) credential helper for a fetch, as [`git_push`] does.
pub(crate) fn git_change(root: &Path, args: &[&str], limit: usize, timeout: Duration, network: bool, trust: Trust) -> Result<GitOutput, String> {
    match Gate::change(root, trust, "start a task")? {
        Gate::Open => {
            // switch/merge/reset run the checkout's hooks (post-checkout, post-merge).
            let mut argv: Vec<std::ffi::OsString> = vec!["-C".into(), git_path(root).as_os_str().to_owned()];
            argv.extend(args.iter().map(Into::into));
            // A phone's start is unattended: isolated while computer use is on, or refused. A
            // desktop call keeps an outer unattended scope (a web tab's `remote_repo_check`).
            let unattended = trust != Trust::Desktop || crate::disclaim::scoped_unattended();
            let command = crate::disclaim::launching_as(unattended, || isolated_command("git".into(), argv, "Git hooks"))?;
            #[cfg(test)]
            let command = tests::recorded(command);
            run_process(command, "Git", limit, timeout)
        }
        Gate::Closed(prefix) => {
            let mut all: Vec<&str> = prefix.iter().map(String::as_str).collect();
            all.extend_from_slice(args);
            let level = if network { Untrusted::Network } else { Untrusted::Local };
            run_git_with(root, &all, limit, false, level, timeout)
        }
    }
}

/// The `-c` overrides of a closed gate that a tool running Git itself (`gh pr create`,
/// `gh repo clone`, `gh pr checkout`…) can inherit, as `GIT_CONFIG_COUNT`/`KEY`/`VALUE`.
pub(crate) const TOOL_GIT_CONFIG: [(&str, &str); 6] = [
    ("core.hooksPath", "/dev/null"),
    ("core.fsmonitor", "false"),
    ("protocol.ext.allow", "never"),
    ("protocol.file.allow", "never"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
];

/// Environment for a tool that runs Git itself on a phone's behalf: nothing for the desktop or
/// a Full-access phone; for an untrusted phone [`UNTRUSTED_ENV`] plus [`TOOL_GIT_CONFIG`] as
/// environment config (which outranks every config file, like `-c`).
pub(crate) fn tool_git_env(trust: Trust) -> Vec<(String, String)> {
    if !trust.untrusted() {
        return Vec::new();
    }
    let mut env: Vec<(String, String)> = UNTRUSTED_ENV.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
    env.push(("GIT_CONFIG_COUNT".into(), TOOL_GIT_CONFIG.len().to_string()));
    for (index, (key, value)) in TOOL_GIT_CONFIG.iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{index}"), key.to_string()));
        env.push((format!("GIT_CONFIG_VALUE_{index}"), value.to_string()));
    }
    env
}

/// `args` after [`SKIP_SUBMODULES`] when hooks are skipped.
fn with_skipped_submodules<'a>(args: &[&'a str], hooks: Hooks) -> Vec<&'a str> {
    let mut all = if hooks == Hooks::Skip { skip_submodule_args() } else { Vec::new() };
    all.extend_from_slice(args);
    all
}

/// `--no-verify` as well as the hooks path when hooks are skipped, for subcommands that take it.
fn with_no_verify<'a>(subcommand: &'a str, rest: &[&'a str], hooks: Hooks) -> Vec<&'a str> {
    let mut args = vec![subcommand];
    if hooks == Hooks::Skip {
        args.push("--no-verify");
    }
    args.extend_from_slice(rest);
    args
}

pub(crate) fn run_git_bounded(
    root: &Path,
    args: &[&str],
    limit: usize,
    commit: bool,
    timeout: Duration,
) -> Result<GitOutput, String> {
    run_git_with(root, args, limit, commit, Untrusted::No, timeout)
}

/// How a Git call treats the checkout's own config beyond hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Untrusted {
    /// The desktop's own call (or one the allowlist already vouched for).
    No,
    /// A phone call with hooks skipped that needs no network: [`UNTRUSTED_ENV`] and
    /// [`UNTRUSTED_ARGS`], so no lazy fetch, credential helper or askpass program runs.
    Local,
    /// A phone push with hooks skipped: [`UNTRUSTED_ENV`] only, since it must reach the remote
    /// with the user's own (global) credential helper; local `credential.*` and
    /// `core.sshCommand` keys are refused by the allowlist before it runs.
    Network,
}

struct GitExecution {
    root: PathBuf,
    #[cfg(unix)]
    program: PathBuf,
    checkout: crate::checkout::CheckoutDir,
    git: crate::checkout::GitCheckout,
}

thread_local! {
    static WORKTREE_DESTINATIONS: std::cell::RefCell<Vec<(crate::checkout::CheckoutDir, crate::checkout::CheckoutDir)>> = const { std::cell::RefCell::new(Vec::new()) };
    // Admission, mutation, and rollback use the same verified repository handles.
    static GIT_EXECUTIONS: std::cell::RefCell<Vec<GitExecution>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A Git action's checkout moved, or its repository metadata changed, after it was opened.
pub(crate) const GIT_CHECKOUT_CHANGED: &str =
    "The Git checkout changed while this action was running. Reload and try again.";

/// The Git wording for the checkout-identity refusals the shared pin reports.
fn git_checkout_error(error: String) -> String {
    if error == crate::checkout::CHECKOUT_CHANGED {
        GIT_CHECKOUT_CHANGED.to_owned()
    } else {
        error
    }
}

/// Runs `action` with Git bound to the verified repository at `root`. The checkout is
/// confined like Design's (pinned root, no-follow opens) but may sit on a network or
/// FUSE mount ([`crate::checkout::with_any_mount`]).
fn with_verified_git<T>(
    root: &Path,
    action: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    use crate::checkout::{in_checkout, open_checkout_dir, resolve_git_checkout, with_any_mount};

    with_any_mount(|| {
        // A folder without its own `.git` is not a repository root, whatever Git would
        // discover above it: say so before the checkout pin can report anything else.
        if fs::symlink_metadata(root.join(".git")).is_err() {
            return Err(NOT_REPOSITORY_ROOT.into());
        }
        let execution = in_checkout(root, |locked| {
            let checkout = open_checkout_dir(root).map_err(|_| GIT_CHECKOUT_CHANGED)?;
            if !checkout.identity().same_directory(&locked.identity()) {
                return Err(GIT_CHECKOUT_CHANGED.into());
            }
            let git = resolve_git_checkout(&checkout).ok_or(GIT_CHECKOUT_CHANGED)?;
            Ok(GitExecution {
                root: root.to_owned(),
                #[cfg(unix)]
                program: verified_git_program()?,
                checkout,
                git,
            })
        })
        .map_err(git_checkout_error)?;
        GIT_EXECUTIONS.with_borrow_mut(|stack| stack.push(execution));
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                GIT_EXECUTIONS.with_borrow_mut(|stack| stack.pop());
            }
        }
        let _guard = Guard;
        action()
    })
}

#[cfg(unix)]
fn verified_git_program() -> Result<PathBuf, String> {
    let mut environment = Command::new("git");
    crate::child_env::sanitize(&mut environment);
    let path = environment
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .map_or_else(
            || std::env::var_os("PATH"),
            |(_, value)| value.map(ToOwned::to_owned),
        );
    let path = path.unwrap_or_else(|| "/usr/bin:/bin".into());
    let parent = std::env::current_dir().ok();
    find_git_in_parent_path(&path, parent.as_deref())
        .ok_or_else(|| "Could not find Git on the host PATH.".into())
}

#[cfg(unix)]
fn find_git_in_parent_path(path: &std::ffi::OsStr, _parent: Option<&Path>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    // Skip empty and relative PATH entries so a hostile working directory can never shadow `git`.
    for dir in std::env::split_paths(path) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join("git");
        if candidate.is_file()
            && std::ffi::CString::new(candidate.as_os_str().as_bytes())
                .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::X_OK) == 0 })
        {
            return Some(candidate);
        }
    }
    None
}

/// Environment for every hooks-skipped phone call: a partial clone (`remote.*.promisor`)
/// would otherwise fetch missing blobs during a diff, through `core.sshCommand` or a
/// credential helper from the repository's own config.
pub(crate) const UNTRUSTED_ENV: [(&str, &str); 2] = [("GIT_NO_LAZY_FETCH", "1"), ("GIT_TERMINAL_PROMPT", "0")];

/// Options for hooks-skipped phone calls that need no network: no credential helper (the
/// empty value clears the whole list) and no askpass program.
pub(crate) const UNTRUSTED_ARGS: [&str; 4] = ["-c", "credential.helper=", "-c", "core.askPass="];

/// Options for every hooks-skipped phone call: no automatic `git maintenance`/`gc --auto`
/// after a commit, merge or worktree change, since gc runs programs of its own
/// (`gc.recentObjectsHook`) from any config file.
pub(crate) const MAINTENANCE_OFF: [&str; 4] = ["-c", "maintenance.auto=false", "-c", "gc.auto=0"];

fn run_git_with(
    root: &Path,
    args: &[&str],
    limit: usize,
    commit: bool,
    untrusted: Untrusted,
    timeout: Duration,
) -> Result<GitOutput, String> {
    #[cfg(unix)]
    let program: std::ffi::OsString = GIT_EXECUTIONS.with_borrow(|stack| {
        stack
            .iter()
            .rev()
            .find(|execution| execution.root == root)
            .map_or_else(|| "git".into(), |execution| execution.program.clone().into_os_string())
    });
    #[cfg(not(unix))]
    let program: std::ffi::OsString = "git".into();
    let mut argv: Vec<std::ffi::OsString> = git_global_args(commit).into_iter().map(Into::into).collect();
    if untrusted == Untrusted::Local {
        argv.extend(UNTRUSTED_ARGS.map(Into::into));
    }
    if untrusted != Untrusted::No {
        argv.extend(MAINTENANCE_OFF.map(Into::into));
    }
    // Every call goes isolated while Isolate agents is on: besides hooks, a status, add, diff
    // or checkout runs the checkout's `filter.*.clean`/`smudge` and textconv programs.
    let mut command = isolated_command(program, argv, "Git")?;
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    if untrusted != Untrusted::No {
        command.envs(UNTRUSTED_ENV);
    }
    #[cfg(test)]
    tests::apply_test_env(&mut command);
    GIT_EXECUTIONS.with_borrow(|stack| {
        if let Some(execution) = stack.iter().rev().find(|entry| entry.root == root) {
            execution
                .git
                .bind_command(&execution.checkout, root, &mut command, args)
                .map_err(git_checkout_error)
        } else {
            command.arg("-C").arg(git_path(root));
            Ok(())
        }
    })?;
    WORKTREE_DESTINATIONS.with_borrow(|stack| {
        if let Some((parent, child)) = stack.last() {
            parent.bind_child_validation(child, &mut command)?;
            #[cfg(all(unix, not(target_os = "linux")))]
            GIT_EXECUTIONS.with_borrow(|executions| {
                let execution = executions
                    .iter()
                    .rev()
                    .find(|entry| entry.root == root)
                    .ok_or(crate::checkout::CHECKOUT_CHANGED)?;
                execution
                    .git
                    .bind_destination_parent(&execution.checkout, parent, &mut command)
            })?;
        }
        Ok::<_, String>(())
    })?;
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_PAGER", "cat")
        .env("GIT_EDITOR", "true")
        .env("LC_ALL", "C");
    let result = run_process(command, "Git", limit, timeout);
    // A failed mutation can still have changed files or the index.
    if commit || args.iter().take_while(|arg| **arg != "--").any(|arg| matches!(*arg,
        "add" | "rm" | "restore" | "reset" | "switch" | "checkout" | "commit" | "merge" |
        "worktree" | "fetch" | "pull" | "push" | "branch" | "update-ref"
    )) {
        repo_engine::invalidate();
    }
    WORKTREE_DESTINATIONS.with_borrow(|stack| {
        if let Some((parent, child)) = stack.last() {
            parent.verify_child(child)?;
        }
        Ok::<_, String>(())
    })?;
    GIT_EXECUTIONS.with_borrow(|stack| {
        if let Some(execution) = stack.iter().rev().find(|entry| entry.root == root) {
            execution.git.verify_binding(&execution.checkout, root)?;
        }
        Ok::<_, String>(())
    })?;
    result
}

/// `program args` as a Command, unchanged.
fn plain_command(program: std::ffi::OsString, args: Vec<std::ffi::OsString>) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    command
}

/// `program args` for a command that runs programs the checkout names (every Git call, whose
/// hooks, filters and textconv come from the checkout's config, and a turn-end check), through the disclaim trampoline while
/// Isolate agents is on, or for an unattended launch while computer use is on (`disclaim::wrap`).
/// Refuses, naming `what` and why it is isolated, rather than run it unisolated.
pub(crate) fn isolated_command(program: std::ffi::OsString, args: Vec<std::ffi::OsString>, what: &str) -> Result<Command, String> {
    let (program, args) = crate::disclaim::wrap(program, args)
        .map_err(|cause| format!("{}, but PandaCode couldn't run {what} isolated: {cause}.", crate::disclaim::reason()))?;
    Ok(plain_command(program, args))
}

/// Run a prepared external command with a null stdin, byte-bounded pipes, and a
/// deadline that also stops the process group, so no tool can hold the app.
pub(crate) fn run_process(
    command: Command,
    tool: &str,
    limit: usize,
    timeout: Duration,
) -> Result<GitOutput, String> {
    run_bounded(command, tool, limit, 16 * 1024, ProcessDeadline::Relative(timeout), None, None)
}

/// `run_process_graceful_until` that is only stopped by its timeout (tests).
#[cfg(all(test, unix))]
pub(crate) fn run_process_graceful(
    command: Command,
    tool: &str,
    limit: usize,
    timeout: Duration,
    grace: Duration,
) -> Result<GitOutput, String> {
    run_process_graceful_until(command, tool, limit, timeout, Graceful { grace, stop: &|| false })
}

/// How a graceful run ends early: `stop` is asked every `STOP_POLL` while it
/// runs, and once it says so the run is stopped as at its timeout.
pub(crate) struct Graceful<'a> {
    pub grace: Duration,
    pub stop: &'a dyn Fn() -> bool,
}

const STOP_POLL: Duration = Duration::from_secs(2);

/// Like `run_process`, but at `timeout` (or once `graceful.stop` says so) the
/// process group is first asked to stop (SIGTERM; on Windows a plain
/// `taskkill /T`) and given `graceful.grace` to exit before it is killed, so a
/// tool can save what it was writing (see `ask_to_stop`); a clean exit when
/// asked still gives its own output.
pub(crate) fn run_process_graceful_until(command: Command, tool: &str, limit: usize, timeout: Duration, graceful: Graceful) -> Result<GitOutput, String> {
    run_bounded(command, tool, limit, 16 * 1024, ProcessDeadline::Relative(timeout), None, Some(graceful))
}

/// Like `run_process`, but feeds `input` to stdin (from a thread, then closes it) and keeps
/// up to `limit` bytes of stderr too, for tools that report their errors there.
pub(crate) fn run_process_with_input(
    command: Command,
    tool: &str,
    limit: usize,
    timeout: Duration,
    input: Option<&[u8]>,
) -> Result<GitOutput, String> {
    run_bounded(command, tool, limit, limit, ProcessDeadline::Relative(timeout), input, None)
}

/// Run with an absolute deadline and a cooperative guard checked before spawning
/// and while the child runs. A guard failure stops and reaps the process group;
/// the error keeps what the process printed before it was stopped.
pub(crate) fn run_process_with_input_until(
    command: Command,
    tool: &str,
    limit: usize,
    deadline: Instant,
    input: Option<&[u8]>,
    running: &dyn Fn() -> Result<(), String>,
) -> Result<GitOutput, Stopped> {
    run_bounded_keeping(command, tool, limit, limit, ProcessDeadline::Guarded { deadline, running }, input, None)
}

#[derive(Clone, Copy)]
enum ProcessDeadline<'a> {
    Relative(Duration),
    Guarded { deadline: Instant, running: &'a dyn Fn() -> Result<(), String> },
}

fn run_bounded(
    command: Command,
    tool: &str,
    limit: usize,
    stderr_limit: usize,
    budget: ProcessDeadline,
    input: Option<&[u8]>,
    graceful: Option<Graceful>,
) -> Result<GitOutput, String> {
    run_bounded_keeping(command, tool, limit, stderr_limit, budget, input, graceful).map_err(String::from)
}

/// How long a stopped process's streams get to deliver what it printed.
const STOPPED_DRAIN: Duration = Duration::from_secs(1);

fn run_bounded_keeping(
    mut command: Command,
    tool: &str,
    limit: usize,
    stderr_limit: usize,
    budget: ProcessDeadline,
    input: Option<&[u8]>,
    graceful: Option<Graceful>,
) -> Result<GitOutput, Stopped> {
    crate::child_env::sanitize(&mut command);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let timed_out = || format!("{tool} operation timed out. Check the repository before retrying.");
    let running = match budget {
        ProcessDeadline::Relative(_) => None,
        ProcessDeadline::Guarded { deadline, running } => {
            running()?;
            if Instant::now() >= deadline {
                return Err(timed_out().into());
            }
            Some(running)
        }
    };
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start {tool}: {e}"))?;
    let process_id = child.id();
    // The job ends the whole tree when it closes; without one, cleanup relies on
    // `taskkill /T /F` alone, so say so where a surviving tree can be traced.
    #[cfg(windows)]
    let job = crate::providers::windows_job::Job::attach(process_id);
    #[cfg(windows)]
    if job.is_none() {
        eprintln!("{tool}: could not place process {process_id} in a Windows job object; cleanup falls back to taskkill");
    }
    #[cfg(windows)]
    let in_job = job.is_some();
    #[cfg(not(windows))]
    let in_job = true;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        let input = input.to_vec();
        // A process that exits without reading gives a broken pipe; its status tells the story.
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let stdout = capture(
        child
            .stdout
            .take()
            .ok_or(format!("Missing {tool} stdout"))?,
        limit,
    );
    let stderr = capture(
        child
            .stderr
            .take()
            .ok_or(format!("Missing {tool} stderr"))?,
        stderr_limit,
    );
    let mut deadline = match budget {
        ProcessDeadline::Relative(timeout) => Instant::now() + timeout,
        ProcessDeadline::Guarded { deadline, .. } => deadline,
    };
    // Most git calls finish in a few ms; back off from 1 ms so they aren't rounded up to 10.
    let mut pause = Duration::from_millis(1);
    let mut next_poll = Instant::now() + STOP_POLL;
    let status = loop {
        let canceled = running.and_then(|running| running().err());
        match crate::crash_guard::os_exec::try_child_exit(&mut child) {
            Ok(Some(status)) => break status,
            Ok(None) if canceled.is_none() && Instant::now() < deadline && !asked_to_stop(graceful.as_ref(), &mut next_poll) => {
                thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
                pause = (pause * 2).min(Duration::from_millis(10));
            }
            Ok(None) => {
                let left = graceful.as_ref().is_some_and(|graceful| ask_to_stop(process_id, graceful.grace, || child_exited(&mut child, process_id)));
                // The leader is not reaped yet: its group id is still ours.
                stop_process_group(process_id, in_job);
                // It exited cleanly when asked to stop: its own status and
                // output (the streams get a moment to close), not a timeout.
                if left {
                    if let Ok(status) = child.wait().map_err(drop).and_then(|status| status.success().then_some(status).ok_or(())) {
                        deadline = Instant::now() + Duration::from_secs(1);
                        break status;
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                // The group is gone, so its pipes close: keep what it printed before.
                let until = Instant::now() + STOPPED_DRAIN;
                let partial = |stream: &mpsc::Receiver<Result<Capture, String>>| {
                    stream.recv_timeout(until.saturating_duration_since(Instant::now())).ok().and_then(Result::ok).unwrap_or_default()
                };
                return Err(Stopped { message: canceled.unwrap_or_else(timed_out), stdout: partial(&stdout), stderr: partial(&stderr) });
            }
            Err(e) => {
                stop_process_group(process_id, in_job);
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string().into());
            }
        }
    };
    let finish = |stream: &mpsc::Receiver<Result<Capture, String>>, name: &str| {
        let drain_deadline = deadline.min(Instant::now() + Duration::from_secs(1));
        let result = loop {
            if let Some(error) = running.and_then(|running| running().err()) {
                break Err(error);
            }
            let remaining = drain_deadline.saturating_duration_since(Instant::now());
            if running.is_some() && Instant::now() >= deadline {
                break Err(timed_out());
            }
            let wait = if running.is_some() { remaining.min(Duration::from_millis(10)) } else { remaining };
            match stream.recv_timeout(wait) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < drain_deadline => continue,
                Err(_) => break Err(format!("{tool} {name} stream did not close")),
            }
        };
        stop_process_group(process_id, in_job);
        result
    };
    let drained_out = finish(&stdout, "output");
    let drained_err = match &drained_out {
        Ok(_) => finish(&stderr, "error"),
        Err(error) => Err(error.clone()),
    };
    match (drained_out, drained_err) {
        (Ok(stdout), Ok(stderr)) => Ok(GitOutput {
            status,
            stdout,
            stderr,
        }),
        // Stopped or out of time while reading what a finished process printed: the group
        // is stopped, so its pipes close; keep that output with the reason.
        (out, err) => {
            let message = out.as_ref().err().or(err.as_ref().err()).cloned().unwrap_or_default();
            let until = Instant::now() + STOPPED_DRAIN;
            let keep = |drained: Result<Capture, String>, stream: &mpsc::Receiver<Result<Capture, String>>| {
                drained.or_else(|_| stream.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(drop).and_then(|r| r.map_err(drop))).unwrap_or_default()
            };
            Err(Stopped { message, stdout: keep(out, &stdout), stderr: keep(err, &stderr) })
        }
    }
}

/// Read-only index enumeration: no refresh, checkout, filters, refs, or index writes.
#[cfg(test)]
pub(crate) type TurnSnapshotPaths = (Vec<String>, Vec<String>, bool);
#[cfg(test)]
pub(crate) fn turn_snapshot_paths(
    root: &Path,
    deadline: Instant,
) -> Result<Option<TurnSnapshotPaths>, String> {
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| "Change tracking exceeded its time budget.".to_owned())
    };
    let output = run_git_bounded(
        root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        1024 * 1024,
        false,
        remaining()?,
    )?;
    if !output.status.success() {
        if String::from_utf8_lossy(&output.stderr.bytes).contains("not a git repository") {
            return Ok(None);
        }
        return checked(output).map(|_| None);
    }
    let mut truncated = output.stdout.truncated;
    let mut parse = |bytes: &[u8]| {
        let end = bytes.iter().rposition(|b| *b == 0).map_or(0, |i| i + 1);
        if end < bytes.len() {
            truncated = true;
        }
        bytes[..end]
            .split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .filter_map(|s| match std::str::from_utf8(s) {
                Ok(path) => Some(path.to_owned()),
                Err(_) => {
                    truncated = true;
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let paths = parse(&output.stdout.bytes);
    let ignored = run_git_bounded(
        root,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
        1024 * 1024,
        false,
        remaining()?,
    )?;
    let ignored = checked(ignored)?;
    let excluded = parse(&ignored.bytes);
    truncated |= ignored.truncated;
    Ok(Some((paths, excluded, truncated)))
}

/// Asks a timed-out process group to stop (SIGTERM) and waits up to `grace`
/// for its leader to exit, without reaping it: the group id stays held until
/// `stop_process_group` has killed whatever is left, so it can't be reused.
/// Whether the leader exited within the grace.
/// Windows spends at most `WINDOWS_GRACE` asking with `taskkill /T` and waiting:
/// that request reaches only processes with a window, so tools run with
/// CREATE_NO_WINDOW (and their children) may ignore it and need the forced
/// stop (`taskkill /T /F`) that follows.
fn ask_to_stop(process_id: u32, grace: Duration, mut exited: impl FnMut() -> bool) -> bool {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(process_id as i32), libc::SIGTERM);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = process_id;
    #[cfg(windows)]
    let grace = grace.min(WINDOWS_GRACE);
    let until = Instant::now() + grace;
    #[cfg(windows)]
    let _ = windows_taskkill(
        process_id,
        false,
        until.min(Instant::now() + TASKKILL_TIMEOUT),
    );
    while Instant::now() < until {
        if exited() {
            return true;
        }
        thread::sleep(
            Duration::from_millis(20).min(until.saturating_duration_since(Instant::now())),
        );
    }
    false
}

/// The most a Windows process gets for graceful shutdown, including `taskkill /T`.
#[cfg(windows)]
const WINDOWS_GRACE: Duration = Duration::from_secs(5);

#[cfg(windows)]
const TASKKILL_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether `taskkill` finished before `deadline`.
#[cfg(windows)]
fn windows_taskkill(process_id: u32, force: bool, deadline: Instant) -> bool {
    if Instant::now() >= deadline {
        return false;
    }
    let mut command = Command::new("taskkill.exe");
    command
        .creation_flags(0x08000000)
        .args(["/PID", &process_id.to_string(), "/T"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if force {
        command.arg("/F");
    }
    match command.spawn() {
        Ok(mut child) => wait_for_windows_cleanup(&mut child, deadline),
        Err(_) => false,
    }
}

/// Whether `child` exited before `deadline`.
#[cfg(windows)]
fn wait_for_windows_cleanup(child: &mut std::process::Child, deadline: Instant) -> bool {
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(
                    Duration::from_millis(10)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            _ => break,
        }
    }
    // Closing the process handle is sufficient on Windows. A wait here
    // could delay the caller's direct kill and reap of the original child.
    let _ = child.kill();
    false
}

/// Whether `graceful.stop` says to stop now, asked at most every `STOP_POLL`.
fn asked_to_stop(graceful: Option<&Graceful>, next_poll: &mut Instant) -> bool {
    let Some(graceful) = graceful.filter(|_| Instant::now() >= *next_poll) else { return false };
    *next_poll = Instant::now() + STOP_POLL;
    (graceful.stop)()
}

/// Whether the child has exited. Unix: unreaped, so its group id stays held
/// for `stop_process_group`; elsewhere `Child` keeps its handle open, so the
/// id can't be reused either.
fn child_exited(child: &mut std::process::Child, process_id: u32) -> bool {
    #[cfg(unix)]
    {
        let _ = child;
        exited_unreaped(process_id)
    }
    #[cfg(not(unix))]
    {
        let _ = process_id;
        matches!(child.try_wait(), Ok(Some(_)))
    }
}

/// Whether the child `process_id` has exited, leaving it unreaped (WNOWAIT).
#[cfg(unix)]
fn exited_unreaped(process_id: u32) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
    let status = unsafe { libc::waitid(libc::P_PID, process_id as libc::id_t, &mut info, flags) };
    status == 0 && unsafe { info.si_pid() } != 0
}

/// `in_job`: Windows only, whether a job object also holds the tree (it ends the
/// tree when `run_process` returns), so a slow `taskkill` need not be reported.
fn stop_process_group(process_id: u32, in_job: bool) {
    #[cfg(unix)]
    // Each Git command owns a fresh group, so timeout cleanup includes its hooks.
    unsafe {
        libc::kill(-(process_id as i32), libc::SIGKILL);
    }
    #[cfg(windows)]
    if !windows_taskkill(process_id, true, Instant::now() + TASKKILL_TIMEOUT) && !in_job {
        eprintln!("taskkill /T /F did not finish for process {process_id} within {TASKKILL_TIMEOUT:?} and no job object holds it; its process tree may still be running");
    }
    #[cfg(not(windows))]
    let _ = in_job;
    #[cfg(not(any(unix, windows)))]
    let _ = process_id;
}

pub(crate) fn checked(output: GitOutput) -> Result<Capture, String> {
    if output.status.success() {
        return Ok(output.stdout);
    }
    let message = String::from_utf8_lossy(&output.stderr.bytes)
        .trim()
        .to_string();
    Err(if message.is_empty() {
        "Git operation failed".into()
    } else {
        message
    })
}

fn repository_root(root: &Path) -> Result<bool, String> {
    let output = run_git(root, &["rev-parse", "--show-toplevel"], 8192, false)?;
    if !output.status.success() {
        // Only a genuine non-repository is an empty Git state. Permission errors,
        // broken configuration, and other failures must remain visible to users.
        if String::from_utf8_lossy(&output.stderr.bytes)
            .trim_start()
            .starts_with("fatal: not a git repository")
        {
            return Ok(false);
        }
        return checked(output).map(|_| false);
    }
    let path = std::str::from_utf8(&output.stdout.bytes)
        .map_err(|_| "Repository path is not UTF-8")?
        .trim_end_matches('\n');
    let reported = fs::canonicalize(path).map_err(|e| e.to_string())?;
    Ok(GIT_EXECUTIONS.with_borrow(|stack| {
        let expected = stack
            .iter()
            .rev()
            .find(|entry| entry.root == root)
            .map_or(root, |entry| entry.checkout.canonical_path());
        reported == expected
    }))
}

const REPOSITORY_TTL: Duration = Duration::from_secs(30);
const MAX_VERIFIED_ROOTS: usize = 128;

/// The desktop inspector can reuse the same snapshot for both kinds of
/// read. Only a real rev-parse seeds the TTL used by phones and mutations.
struct RootVerification {
    updated_at: Instant,
    git: Option<Instant>,
    snapshot: Option<Arc<repo_engine::Repository>>,
}

fn verified_repositories() -> &'static Mutex<HashMap<PathBuf, RootVerification>> {
    static VERIFIED: OnceLock<Mutex<HashMap<PathBuf, RootVerification>>> = OnceLock::new();
    VERIFIED.get_or_init(Default::default)
}

// Both real Git proofs and inspector snapshots share the hard bound. Refreshing
// a snapshot affects eviction order only, never the lifetime of a Git proof.
fn verification_entry<'a>(
    verified: &'a mut HashMap<PathBuf, RootVerification>,
    root: &Path,
    now: Instant,
) -> &'a mut RootVerification {
    if verified.len() >= MAX_VERIFIED_ROOTS && !verified.contains_key(root) {
        if let Some((oldest, _)) = verified.iter().min_by_key(|(_, entry)| entry.updated_at) {
            verified.remove(&oldest.clone());
        }
    }
    let entry = verified.entry(root.to_owned()).or_insert(RootVerification {
        updated_at: now,
        git: None,
        snapshot: None,
    });
    entry.updated_at = now;
    entry
}

fn remember_git_root(root: &Path) {
    if let Ok(mut verified) = verified_repositories().lock() {
        let now = Instant::now();
        verification_entry(&mut verified, root, now).git = Some(now);
    }
}

fn forget_repository(root: &Path) {
    if let Ok(mut verified) = verified_repositories().lock() {
        verified.remove(root);
    }
}

/// Roots whose Git call was refused because it had to run isolated (the trampoline refused,
/// or the isolated Git was denied the folder), with the refusal. Without it every refresh
/// would spawn two refused trampolines again (`rev-parse`, then `status`).
fn refused_repositories() -> &'static Mutex<HashMap<PathBuf, (Instant, String)>> {
    static REFUSED: OnceLock<Mutex<HashMap<PathBuf, (Instant, String)>>> = OnceLock::new();
    REFUSED.get_or_init(Default::default)
}

fn remember_refusal(
    refused: &mut HashMap<PathBuf, (Instant, String)>,
    root: &Path,
    error: &str,
    now: Instant,
) {
    refused.retain(|_, (at, _)| now.duration_since(*at) < REPOSITORY_TTL);
    if refused.len() >= MAX_VERIFIED_ROOTS && !refused.contains_key(root) {
        if let Some((oldest, _)) = refused.iter().min_by_key(|(_, (at, _))| *at) {
            refused.remove(&oldest.clone());
        }
    }
    refused.insert(root.to_owned(), (now, error.to_owned()));
}

/// A refusal of `root`'s isolated Git from the last `REPOSITORY_TTL`, while Git still runs
/// isolated here (turning computer use off, or an attended call, asks Git again).
fn refused_lately(root: &Path) -> Option<String> {
    if !crate::disclaim::active() {
        return None;
    }
    let refused = refused_repositories().lock().ok()?;
    refused.get(root).filter(|(at, _)| at.elapsed() < REPOSITORY_TTL).map(|(_, error)| error.clone())
}

/// Whether `error` is isolation refusing Git rather than the repository: the trampoline's or
/// `isolated_command`'s own refusal, or EPERM for a checkout under a folder macOS privacy
/// protects ([`tcc_protected`]), which the disclaimed Git is denied. EPERM elsewhere is a
/// real permission error and is asked again.
fn isolation_refusal(root: &Path, error: &str) -> bool {
    crate::disclaim::active() && (error.contains(" isolated: ") || (error.contains("Operation not permitted") && tcc_protected(root, dirs::home_dir())))
}

/// Whether `root` is inside `~/Desktop`, `~/Documents` or `~/Downloads`, the folders macOS
/// privacy (TCC) withholds from a disclaimed process that has no grant of its own.
fn tcc_protected(root: &Path, home: Option<PathBuf>) -> bool {
    home.is_some_and(|home| ["Desktop", "Documents", "Downloads"].iter().any(|folder| root.starts_with(home.join(folder))))
}

/// After a Git read of `root`: a refusal is remembered (the repository is not forgotten, as
/// nothing about it changed); any other failure may mean it is gone, so it is verified again.
fn settle_read<T>(root: &Path, result: &Result<T, String>) {
    match result {
        Ok(_) => {
            if let Ok(mut refused) = refused_repositories().lock() {
                refused.remove(root);
            }
        }
        Err(error) if isolation_refusal(root, error) => {
            if let Ok(mut refused) = refused_repositories().lock() {
                remember_refusal(&mut refused, root, error, Instant::now());
            }
        }
        Err(_) => forget_repository(root),
    }
}

const NOT_REPOSITORY_ROOT: &str = "Open the Git repository's root folder to use Git actions";

fn require_repository(root: &Path) -> Result<(), String> {
    if is_repository(root)? {
        Ok(())
    } else {
        Err(NOT_REPOSITORY_ROOT.into())
    }
}

/// `repository_root`, remembered for `REPOSITORY_TTL` while `.git` still looks intact.
pub(crate) fn is_repository(root: &Path) -> Result<bool, String> {
    let fresh = verified_repositories()
        .lock()
        .is_ok_and(|verified| verified.get(root).and_then(|entry| entry.git).is_some_and(|at| at.elapsed() < REPOSITORY_TTL));
    // The `.git` check catches a repository removed or moved since it was verified, which
    // would otherwise let Git fall back to an enclosing repository.
    let git = root.join(".git");
    if fresh && (git.is_file() || git.join("HEAD").is_file()) {
        return Ok(true);
    }
    forget_repository(root);
    let repository = repository_root(root)?;
    if repository {
        remember_git_root(root);
    }
    Ok(repository)
}

// Revalidate metadata outside the lock on every read before sharing a snapshot.
fn inspection_root(root: &Path, trust: Trust) -> Result<(bool, Option<Arc<repo_engine::Repository>>), String> {
    if repo_engine::eligible(trust) {
        if let Some(repo) = repo_engine::resolve(root) {
            let mut verified = verified_repositories().lock().unwrap_or_else(|e| e.into_inner());
            let snapshot = &mut verification_entry(&mut verified, root, Instant::now()).snapshot;
            if snapshot.as_deref() != Some(&repo) {
                *snapshot = Some(Arc::new(repo));
            }
            return Ok((true, snapshot.clone()));
        }
    }
    is_repository(root).map(|found| (found, None))
}

/// `git status`; an untrusted phone's through [`Gate::read`] with `--ignore-submodules=all`
/// (filters off, a config that could run a program refused), since a status refresh may run
/// clean filters and recurse into submodules with their own config.
pub fn git_status(root: &Path, trust: Trust) -> Result<GitStatus, String> {
    if let Some(refusal) = refused_lately(root) {
        return Err(refusal);
    }
    let status = inspection_root(root, trust).and_then(|(repository, snapshot)| {
        if !repository {
            return Ok(GitStatus { branch: String::new(), files: vec![], is_repo: false });
        }
        Gate::read(root, trust).and_then(|gate| repo_engine::status(snapshot, || status_with(root, gate.prefix())))
    });
    // As in `git_diff`: a failure may mean the repository is gone, unless isolation refused it.
    settle_read(root, &status);
    status
}

/// `git status` for a root already known to be the repository root, with [`inspection_args`]
/// for a closed [`Gate`].
fn status_with(root: &Path, untrusted: Option<&[String]>) -> Result<GitStatus, String> {
    status_limited(root, untrusted, STATUS_LIMIT, FILE_COUNT_LIMIT)
}

/// [`status_with`] reading up to `bytes` of output and `files` changed files.
fn status_limited(root: &Path, untrusted: Option<&[String]>, bytes: usize, files: usize) -> Result<GitStatus, String> {
    let args = inspection_args(untrusted, &["status", "--porcelain=v1", "--branch", "-z", "--untracked-files=all"]);
    parse_status_limited(checked(run_git_inspecting(root, &args, bytes, untrusted.is_some())?)?, files)
}

/// [`git_status`] for a whole-checkout action, which moves its files in chunks: up to
/// [`ALL_FILE_COUNT_LIMIT`] changed files instead of the 5,000 a list shows.
pub fn git_status_all(root: &Path, trust: Trust) -> Result<GitStatus, String> {
    require_repository(root)?;
    let gate = Gate::read(root, trust)?;
    status_limited(root, gate.prefix(), ALL_STATUS_LIMIT, ALL_FILE_COUNT_LIMIT)
}

/// Porcelain v1 `-z --branch` output as a [`GitStatus`], refusing more than `limit` changed files.
fn parse_status_limited(output: Capture, limit: usize) -> Result<GitStatus, String> {
    if output.truncated {
        return Err("Git status exceeds the inspection limit; use Git in the terminal".into());
    }
    let mut parts = output
        .bytes
        .split(|byte| *byte == 0)
        .filter(|v| !v.is_empty());
    let mut branch = String::new();
    let mut files = Vec::new();
    while let Some(entry) = parts.next() {
        if entry.starts_with(b"## ") {
            let header =
                std::str::from_utf8(&entry[3..]).map_err(|_| "Branch name is not UTF-8")?;
            branch = header
                .strip_prefix("No commits yet on ")
                .or_else(|| header.strip_prefix("Initial commit on "))
                .unwrap_or(header)
                .split("...")
                .next()
                .unwrap_or(header)
                .to_string();
            continue;
        }
        if entry.len() < 4 || entry[2] != b' ' {
            return Err("Invalid Git status response".into());
        }
        let path = std::str::from_utf8(&entry[3..])
            .map_err(|_| "A changed filename is not UTF-8")?
            .to_string();
        // `-z` names a rename's or copy's source in the next record.
        let orig_path = if matches!(entry[0], b'R' | b'C') || matches!(entry[1], b'R' | b'C') {
            let orig = parts.next().ok_or("Incomplete Git rename record")?;
            Some(std::str::from_utf8(orig).map_err(|_| "A changed filename is not UTF-8")?.to_string())
        } else {
            None
        };
        files.push(GitFile {
            path,
            index: char::from(entry[0]).to_string(),
            working: char::from(entry[1]).to_string(),
            orig_path,
        });
        if files.len() > limit {
            return Err(format!("More than {} changed files; use Git in the terminal", thousands(limit)));
        }
    }
    Ok(GitStatus {
        branch,
        files,
        is_repo: true,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoStatus {
    pub label: String,
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<GitFile>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusAll {
    pub branch: String,
    pub files: Vec<GitFile>,
    pub is_repo: bool,
    pub repos: Vec<RepoStatus>,
}

/// Ahead/behind against the upstream; a checkout without one reports 0/0.
fn ahead_behind(root: &Path) -> (u32, u32) {
    let Ok(output) = run_git(
        root,
        &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
        8192,
        false,
    ) else {
        return (0, 0);
    };
    if !output.status.success() {
        return (0, 0);
    }
    let counts = String::from_utf8_lossy(&output.stdout.bytes);
    let mut parts = counts.split_whitespace();
    let ahead = parts.next().and_then(|value| value.parse().ok()).unwrap_or(0);
    let behind = parts.next().and_then(|value| value.parse().ok()).unwrap_or(0);
    (ahead, behind)
}

/// One status entry per folder of a task, in folder order, each read from its
/// effective checkout; plain folders report nothing. The top level keeps
/// mirroring the primary repository exactly as the single-repo payload.
pub fn git_status_per_folder(folders: &[crate::storage::RepoFolder], trust: Trust) -> GitStatusAll {
    let mut entries: Vec<(bool, RepoStatus)> = Vec::with_capacity(folders.len());
    for folder in folders {
        let label = folder.label.clone();
        let entry = match git_status(&folder.path, trust) {
            Ok(status) if status.is_repo => {
                let (ahead, behind) = ahead_behind(&folder.path);
                (
                    true,
                    RepoStatus {
                        label,
                        branch: status.branch,
                        ahead,
                        behind,
                        files: status.files,
                    },
                )
            }
            _ => (
                false,
                RepoStatus {
                    label,
                    branch: String::new(),
                    ahead: 0,
                    behind: 0,
                    files: Vec::new(),
                },
            ),
        };
        entries.push(entry);
    }
    let primary = entries.first();
    GitStatusAll {
        branch: primary.map_or_else(String::new, |(_, repo)| repo.branch.clone()),
        files: primary.map_or_else(Vec::new, |(_, repo)| repo.files.clone()),
        is_repo: primary.is_some_and(|(is_repo, _)| *is_repo),
        repos: entries.into_iter().map(|(_, repo)| repo).collect(),
    }
}

fn diff_text(bytes: &[u8], truncated: bool) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if truncated || text.len() > DIFF_LIMIT {
        let mut end = (DIFF_LIMIT - TRUNCATED.len()).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(TRUNCATED);
    }
    text
}

/// The path itself when Git reports it untracked (exact match, as in `git status`).
fn untracked_path(root: &Path, path: &str, untrusted: Option<&[String]>) -> Result<Vec<String>, String> {
    let mut args: Vec<&str> = untrusted.map(|prefix| prefix.iter().map(String::as_str).collect()).unwrap_or_default();
    args.extend(["ls-files", "--others", "--exclude-standard", "-z", "--", path]);
    let output = checked(run_git_inspecting(root, &args, STATUS_LIMIT, untrusted.is_some())?)?;
    let untracked = output.bytes.split(|byte| *byte == 0).any(|entry| entry == path.as_bytes());
    Ok(if untracked { vec![path.to_string()] } else { Vec::new() })
}

/// `git diff` (with untracked files); an untrusted phone's as in [`git_status`].
pub fn git_diff(root: &Path, path: Option<String>, staged: bool, trust: Trust) -> Result<String, String> {
    git_diff_counted(root, path, staged, trust).map(|(diff, _)| diff)
}

/// [`git_diff`] and how many files it left out. A phone's diff ([`Trust::Phone`], whatever its
/// switch) never shows a file with more than one hard link ([`hard_linked`]), tracked or
/// untracked, as `files.read` refuses one (docs/remote-access.md, Round 12); the desktop's is
/// unchanged and leaves nothing out.
pub fn git_diff_counted(root: &Path, path: Option<String>, staged: bool, trust: Trust) -> Result<(String, usize), String> {
    if let Some(refusal) = refused_lately(root) {
        return Err(refusal);
    }
    let diff = diff_repository(root, path, staged, trust);
    // A failure may mean the repository is gone; verify it again next time (not a refusal).
    settle_read(root, &diff);
    diff
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareCommit {
    pub hash: String,
    pub short: String,
    pub subject: String,
}
/// What a branch adds to a base: the commits (newest first) and the files they change.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCompare {
    pub base: String,
    pub files: Vec<GitFile>,
    pub commits: Vec<CompareCommit>,
}

/// The revisions a comparison diffs: `base...HEAD` (everything since the merge base), or one
/// commit against its first parent. `base` and `commit` are user text, so they are checked
/// before they reach Git: no leading `-`, a resolvable commit, and a full hex hash.
fn compare_revisions(root: &Path, untrusted: Option<&[String]>, base: &str, commit: Option<&str>) -> Result<Vec<String>, String> {
    let verify = |rev: &str| -> Result<bool, String> {
        let spec = format!("{rev}^{{commit}}");
        let args = inspection_args(untrusted, &["rev-parse", "--verify", "--quiet", &spec]);
        Ok(run_git_inspecting(root, &args, 8192, untrusted.is_some())?.status.success())
    };
    if let Some(commit) = commit {
        if !(40..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) || !verify(commit)? {
            return Err("That commit is not in this repository".into());
        }
        let parent = format!("{commit}^1");
        // A root commit diffs against the empty tree.
        let from = if verify(&parent)? { parent } else { "4b825dc642cb6eb9a416736b4d1bf0b4f5ec1cc".to_string() };
        return Ok(vec![from, commit.to_string()]);
    }
    if base.is_empty() || base.starts_with('-') || base.chars().any(|c| c.is_control() || c.is_whitespace()) || !verify(base)? {
        return Err(format!("Cannot compare with \"{base}\": it is not a branch or commit in this repository"));
    }
    Ok(vec![format!("{base}...HEAD")])
}

/// The commits and changed files of the current branch against `base` (the commits since the
/// merge base), or of the single `commit` among them.
pub fn git_compare(root: &Path, base: &str, commit: Option<&str>, trust: Trust) -> Result<GitCompare, String> {
    require_repository(root)?;
    let gate = Gate::read(root, trust)?;
    let untrusted = gate.prefix();
    let revisions = compare_revisions(root, untrusted, base, None)?;
    let range = if let Some(commit) = commit { compare_revisions(root, untrusted, base, Some(commit))? } else { revisions };
    let mut args: Vec<&str> = DIFF_PREFIX_CONFIG.to_vec();
    args.extend(inspection_args(untrusted, &["diff", "--no-ext-diff", "--no-textconv", "--submodule=short", "--name-status", "--no-renames", "-z"]));
    args.extend(range.iter().map(String::as_str));
    args.push("--");
    let names = checked(run_git_inspecting(root, &args, STATUS_LIMIT, untrusted.is_some())?)?;
    if names.truncated {
        return Err("Git status exceeds the 1 MiB inspection limit".into());
    }
    let mut parts = names.bytes.split(|byte| *byte == 0).filter(|v| !v.is_empty());
    let mut files = Vec::new();
    while let (Some(code), Some(path)) = (parts.next(), parts.next()) {
        files.push(GitFile {
            path: String::from_utf8_lossy(path).into_owned(),
            index: String::from_utf8_lossy(&code[..1]).into_owned(),
            working: " ".into(),
            orig_path: None,
        });
        if files.len() > FILE_COUNT_LIMIT {
            return Err(format!("More than {} changed files; use Git in the terminal", thousands(FILE_COUNT_LIMIT)));
        }
    }
    let log_range = format!("{base}..HEAD");
    let mut args: Vec<&str> = inspection_args(untrusted, &["log", "--no-color", "--max-count=300", "-z", "--format=%H%x1f%h%x1f%s"]).to_vec();
    args.push(&log_range);
    args.push("--");
    let log = checked(run_git_inspecting(root, &args, STATUS_LIMIT, untrusted.is_some())?)?;
    let commits = log
        .bytes
        .split(|byte| *byte == 0)
        .filter(|v| !v.is_empty())
        .filter_map(|record| {
            let text = String::from_utf8_lossy(record);
            let mut fields = text.trim_start_matches('\n').splitn(3, '\u{1f}');
            Some(CompareCommit { hash: fields.next()?.into(), short: fields.next()?.into(), subject: fields.next()?.into() })
        })
        .collect();
    Ok(GitCompare { base: base.to_string(), files, commits })
}

/// The diff of one file in a [`git_compare`].
pub fn git_compare_diff(root: &Path, base: &str, commit: Option<&str>, path: &str, trust: Trust) -> Result<String, String> {
    require_repository(root)?;
    let gate = Gate::read(root, trust)?;
    let untrusted = gate.prefix();
    scoped_path(root, path)?;
    let range = compare_revisions(root, untrusted, base, commit)?;
    let mut args: Vec<&str> = DIFF_PREFIX_CONFIG.to_vec();
    args.extend(inspection_args(untrusted, &[
        "diff", DIFF_PATH_PREFIXES[0], DIFF_PATH_PREFIXES[1], "--no-ext-diff", "--no-textconv", "--no-color", "--submodule=short", "--no-renames", "--unified=3",
    ]));
    args.extend(range.iter().map(String::as_str));
    args.extend(["--", path]);
    let output = checked(run_git_inspecting(root, &args, DIFF_LIMIT, untrusted.is_some())?)?;
    Ok(diff_text(&output.bytes, output.truncated))
}

fn diff_repository(root: &Path, path: Option<String>, staged: bool, trust: Trust) -> Result<(String, usize), String> {
    let (repository, snapshot) = inspection_root(root, trust)?;
    if !repository {
        return Err(NOT_REPOSITORY_ROOT.into());
    }
    let gate = Gate::read(root, trust)?;
    repo_engine::diff(snapshot, path.clone(), staged, || {
        diff_with(root, path, staged, gate.prefix(), matches!(trust, Trust::Phone { .. }))
    })
}

/// The refusal of a hard-linked file to a phone (`files.read`, `git.stage`…).
pub const HARD_LINK_REFUSED: &str = "This file is hard-linked elsewhere, so PandaCode won't open it from your phone.";

/// The refusal of a phone's `git.stage {all}` or `git.commit` that would put the hard-linked
/// `name` into Git, naming it.
pub fn hard_link_refused_named(name: &str, action: &str) -> String {
    format!("{name} is hard-linked elsewhere, so PandaCode won't {action} it from your phone.")
}

/// Most bytes of pathspecs one phone diff names on its command line; a longer list (when a
/// hard link forces explicit paths) runs as several diffs, well under ARG_MAX and Windows'
/// 32K command line. `git diff` has no `--pathspec-from-file`.
const PATHSPEC_CHUNK_BYTES: usize = 8 * 1024;

/// `names` in order, split into runs of at most `budget` bytes (a name over it runs alone).
fn pathspec_chunks(names: &[String], budget: usize) -> Vec<&[String]> {
    let (mut chunks, mut start, mut used) = (Vec::new(), 0, 0);
    for (index, name) in names.iter().enumerate() {
        let size = name.len() + 1;
        if index > start && used + size > budget {
            chunks.push(&names[start..index]);
            (start, used) = (index, 0);
        }
        used += size;
    }
    if start < names.len() {
        chunks.push(&names[start..]);
    }
    chunks
}

/// Whether `path` (followed through symlinks, as a reader would) is a regular file with more
/// than one hard link: a name inside a project for a file that may live anywhere (`~/.ssh/id_rsa`),
/// carrying neither a secret name nor a symlink. Missing files and folders are not.
pub fn hard_linked(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.nlink() > 1)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// The changed tracked files of a diff (`--name-only --no-renames`, so both sides of a rename)
/// split into those to show and how many are [`hard_linked`]: `None` when none is, so the
/// diff runs as before; otherwise the names to show, passed as (literal) pathspecs.
fn without_hard_links(root: &Path, path: Option<&str>, staged: bool, untrusted: Option<&[String]>) -> Result<(Option<Vec<String>>, usize), String> {
    let (linked, shown): (Vec<String>, Vec<String>) = changed_names(root, path, staged, untrusted)?
        .into_iter()
        .partition(|name| hard_linked(&root.join(name)));
    Ok(if linked.is_empty() { (None, 0) } else { (Some(shown), linked.len()) })
}

/// The changed tracked files of a diff (`--name-only --no-renames`, so both sides of a rename).
fn changed_names(root: &Path, path: Option<&str>, staged: bool, untrusted: Option<&[String]>) -> Result<Vec<String>, String> {
    let mut args: Vec<&str> = DIFF_PREFIX_CONFIG.to_vec();
    args.extend(inspection_args(untrusted, &["diff", "--no-ext-diff", "--no-textconv", "--submodule=short", "--name-only", "--no-renames", "-z"]));
    if staged {
        args.push("--cached");
    }
    args.push("--");
    args.extend(path);
    let names = checked(run_git_inspecting(root, &args, STATUS_LIMIT, untrusted.is_some())?)?;
    if names.truncated {
        return Err("Git status exceeds the 1 MiB inspection limit".into());
    }
    Ok(names
        .bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect())
}

/// Options before `diff` that switch off the checkout's own prefix settings
/// (`diff.noprefix`, `diff.mnemonicPrefix`); [`DIFF_PATH_PREFIXES`] then fixes the prefixes.
const DIFF_PREFIX_CONFIG: [&str; 4] = ["-c", "diff.noprefix=false", "-c", "diff.mnemonicPrefix=false"];

/// Round 10: every diff names its files `a/<path>` and `b/<path>`, whatever `diff.srcPrefix`,
/// `diff.dstPrefix`, `diff.noprefix` or `diff.mnemonicPrefix` say, so the host's secret-file
/// filter (`remote::host`, which reads the `diff --git` headers) always recognises a path.
const DIFF_PATH_PREFIXES: [&str; 2] = ["--src-prefix=a/", "--dst-prefix=b/"];

/// The diff of a repository root and how many files it left out; `untrusted` as in
/// [`inspection_args`]; `skip_links` leaves out [`hard_linked`] files.
fn diff_with(root: &Path, path: Option<String>, staged: bool, untrusted: Option<&[String]>, skip_links: bool) -> Result<(String, usize), String> {
    let target = path.as_deref().map(|path| scoped_path(root, path)).transpose()?;
    if skip_links && target.as_deref().is_some_and(hard_linked) {
        return Ok((String::new(), 1));
    }
    let (shown, mut skipped) = if skip_links { without_hard_links(root, path.as_deref(), staged, untrusted)? } else { (None, 0) };
    let mut args: Vec<&str> = DIFF_PREFIX_CONFIG.to_vec();
    args.extend(inspection_args(untrusted, &[
        "diff",
        DIFF_PATH_PREFIXES[0],
        DIFF_PATH_PREFIXES[1],
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--submodule=short",
        "--unified=3",
    ]));
    if staged {
        args.push("--cached");
    }
    args.push("--");
    let mut output = match &shown {
        // Every tracked change is a hard-linked file: no tracked diff at all.
        Some(shown) if shown.is_empty() => Capture { bytes: Vec::new(), truncated: false },
        Some(shown) => {
            // In bounded chunks: the list may be long (ARG_MAX). Git sorts the names, so the
            // chunks' diffs concatenate in the same order one diff would print them.
            let mut output = Capture { bytes: Vec::new(), truncated: false };
            for chunk in pathspec_chunks(shown, PATHSPEC_CHUNK_BYTES) {
                let remaining = DIFF_LIMIT.saturating_sub(output.bytes.len());
                if remaining == 0 {
                    output.truncated = true;
                    break;
                }
                let mut chunk_args = args.clone();
                chunk_args.extend(chunk.iter().map(String::as_str));
                let part = checked(run_git_inspecting(root, &chunk_args, remaining, untrusted.is_some())?)?;
                output.bytes.extend_from_slice(&part.bytes);
                output.truncated |= part.truncated;
                if output.truncated {
                    break;
                }
            }
            output
        }
        None => {
            args.extend(path.as_deref());
            checked(run_git_inspecting(root, &args, DIFF_LIMIT, untrusted.is_some())?)?
        }
    };
    if !staged && !output.truncated {
        // `git diff` omits untracked files. Preview them without altering the index.
        let untracked = match &path {
            // A path with tracked changes can't be untracked; otherwise ask about it alone.
            Some(path) if output.bytes.is_empty() && target.as_ref().is_some_and(|t| t.is_file()) => {
                untracked_path(root, path, untrusted)?
            }
            Some(_) => vec![],
            None => status_with(root, untrusted)?
                .files
                .into_iter()
                .filter(|file| file.index == "?")
                .map(|file| file.path)
                .collect(),
        };
        for file in untracked {
            let target = scoped_path(root, &file)?;
            if !target.is_file() {
                continue;
            }
            if skip_links && hard_linked(&target) {
                skipped += 1;
                continue;
            }
            let remaining = DIFF_LIMIT.saturating_sub(output.bytes.len());
            if remaining == 0 {
                output.truncated = true;
                break;
            }
            let mut args: Vec<&str> = DIFF_PREFIX_CONFIG.to_vec();
            args.extend(untrusted.into_iter().flatten().map(String::as_str));
            args.extend(["diff", DIFF_PATH_PREFIXES[0], DIFF_PATH_PREFIXES[1], "--no-index", "--no-ext-diff", "--no-textconv", "--no-color", "--", "/dev/null", &file]);
            let result = run_git_inspecting(root, &args, remaining, untrusted.is_some())?;
            if result.status.success() || result.status.code() == Some(1) {
                output.bytes.extend_from_slice(&result.stdout.bytes);
                output.truncated |= result.stdout.truncated;
                if output.truncated {
                    break;
                }
            } else {
                checked(result)?;
            }
        }
    }
    Ok((diff_text(&output.bytes, output.truncated), skipped))
}

/// Stage or unstage files: `add` runs clean filters, so an untrusted phone's goes through
/// [`Gate::change`]. A phone ([`Trust::Phone`]) never stages a [`hard_linked`] file, whose
/// copy in Git would later leak through a diff or a push ([`HARD_LINK_REFUSED`]).
pub fn git_stage(root: &Path, paths: Vec<String>, staged: bool, trust: Trust) -> Result<(), String> {
    stage_limited(root, paths, staged, trust, FILE_COUNT_LIMIT)
}

/// [`git_stage`] for a whole-checkout action (`git.stage {all}`): up to
/// [`ALL_FILE_COUNT_LIMIT`] paths, which [`folder_free`] has already filtered.
pub fn git_stage_all(root: &Path, paths: Vec<String>, staged: bool, trust: Trust) -> Result<(), String> {
    stage_limited(root, paths, staged, trust, ALL_FILE_COUNT_LIMIT)
}

/// `paths` without the folders and gitlinks (`sub/` for an untracked nested repository, `sub`
/// for a changed submodule pointer) that [`git_stage`] and [`git_discard`] refuse, with how
/// many were left out. A path that does not resolve is kept, so the action names its error.
pub fn folder_free(root: &Path, paths: Vec<String>) -> (Vec<String>, usize) {
    let total = paths.len();
    let kept: Vec<String> = paths.into_iter().filter(|path| !is_folder_row(root, path)).collect();
    let skipped = total - kept.len();
    (kept, skipped)
}

fn is_folder_row(root: &Path, path: &str) -> bool {
    path.ends_with('/')
        || path.ends_with('\\')
        || normalize_relative_path(path)
            .ok()
            .and_then(|normalized| scoped_path(root, &normalized).ok())
            .is_some_and(|target| target.is_dir())
}

/// `4,500`-style digits for a refusal.
fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Runs `command -- <chunk>` through `gate` for each [`PATHSPEC_CHUNK_BYTES`] run of `paths`.
fn git_in_chunks(gate: &Gate, root: &Path, command: &[&str], paths: &[String]) -> Result<(), String> {
    for chunk in pathspec_chunks(paths, PATHSPEC_CHUNK_BYTES) {
        let mut args = command.to_vec();
        args.push("--");
        args.extend(chunk.iter().map(String::as_str));
        checked(gate.git(root, &args, 16 * 1024)?)?;
    }
    Ok(())
}

fn stage_limited(root: &Path, paths: Vec<String>, staged: bool, trust: Trust, limit: usize) -> Result<(), String> {
    require_repository(root)?;
    if paths.is_empty() || paths.len() > limit {
        return Err(format!("Select between 1 and {} files", thousands(limit)));
    }
    for path in &paths {
        let target = scoped_path(root, path)?;
        if target.is_dir() {
            return Err("Select individual files to stage or unstage".into());
        }
        if staged && matches!(trust, Trust::Phone { .. }) && hard_linked(&target) {
            return Err(HARD_LINK_REFUSED.into());
        }
    }
    let gate = Gate::change(root, trust, if staged { "stage files" } else { "unstage files" })?;
    let mut paths = paths;
    let command: &[&str] = if staged {
        &["add"]
    } else {
        let head = gate.git(root, &["rev-parse", "--verify", "HEAD"], 8192)?;
        if head.status.success() {
            // A staged rename (or copy) lists only its new path: unstaging it resets the
            // source too, so the index ends at HEAD rather than with a staged delete.
            let sources = index_sources(&gate, root, &paths, &["R", "C"])?;
            paths = with_sources(paths, sources);
            &["reset", "--quiet", "HEAD"]
        } else {
            &["rm", "--cached", "--ignore-unmatch", "--quiet"]
        }
    };
    git_in_chunks(&gate, root, command, &paths)
}

/// `paths` followed by each of `sources` it does not already name, de-duplicated.
fn with_sources(mut paths: Vec<String>, sources: Vec<String>) -> Vec<String> {
    for source in sources {
        let normalized_source = normalize_relative_path(&source).ok();
        if !paths.iter().any(|path| {
            path == &source
                || normalized_source
                    .as_deref()
                    .is_some_and(|src| normalize_relative_path(path).ok().as_deref() == Some(src))
        }) {
            paths.push(source);
        }
    }
    paths
}

/// Paths of `paths` that `ls-tree HEAD` / `ls-files` (`list`) names, NUL-separated output.
/// Runs one listing per [`PATHSPEC_CHUNK_BYTES`] run of `paths`.
fn listed_paths(gate: &Gate, root: &Path, list: &[&str], paths: &[String]) -> Result<std::collections::HashSet<String>, String> {
    let mut listed = std::collections::HashSet::new();
    for chunk in pathspec_chunks(paths, PATHSPEC_CHUNK_BYTES) {
        let mut args = list.to_vec();
        args.push("--");
        args.extend(chunk.iter().map(String::as_str));
        let output = checked(gate.git(root, &args, 4 * 1024 * 1024)?)?;
        listed.extend(output.bytes.split(|byte| *byte == 0).filter(|name| !name.is_empty()).map(|name| String::from_utf8_lossy(name).into_owned()));
    }
    Ok(listed)
}

/// Discard uncommitted changes to `paths`: a file HEAD has is restored from HEAD (index and
/// worktree); a file only the index has (newly added) is removed from both; an untracked file
/// is deleted, and only because it is named here. Directories are refused, and a path with
/// nothing to discard is left alone, so a retry changes nothing. Checkout runs smudge filters,
/// so an untrusted phone's call goes through [`Gate::change`].
#[cfg(test)]
pub fn git_discard(root: &Path, paths: Vec<String>, trust: Trust) -> Result<usize, String> {
    git_discard_checked(root, paths, trust, |_, _| Ok(()))
}

pub(crate) fn git_discard_checked(
    root: &Path,
    paths: Vec<String>,
    trust: Trust,
    check: impl FnOnce(&[String], &[String]) -> Result<(), String>,
) -> Result<usize, String> {
    with_verified_git(root, || discard_files_in(root, paths, trust, check))
}

fn discard_files_in(
    root: &Path,
    paths: Vec<String>,
    trust: Trust,
    check: impl FnOnce(&[String], &[String]) -> Result<(), String>,
) -> Result<usize, String> {
    require_repository(root)?;
    let checkout_token_before_discard = crate::checkout::checkout_token(root)?;
    if paths.is_empty() || paths.len() > FILE_COUNT_LIMIT {
        return Err("Select between 1 and 5,000 files".into());
    }
    let paths = normalize_relative_paths(paths)?;
    for path in &paths {
        if scoped_path(root, path)?.is_dir() {
            return Err("Select individual files to discard".into());
        }
    }
    let gate = Gate::change(root, trust, "discard changes")?;
    let has_head = gate.git(root, &["rev-parse", "--verify", "--quiet", "HEAD"], 8192)?.status.success();
    let in_head = if has_head {
        listed_paths(
            &gate,
            root,
            &["ls-tree", "--full-tree", "-z", "-r", "--name-only", "HEAD"],
            &paths,
        )?
    } else {
        Default::default()
    };
    let in_index = listed_paths(&gate, root, &["ls-files", "-z", "--cached"], &paths)?;
    // A staged rename lists only its new path: discarding it must bring the old one back too.
    let sources = if has_head { index_sources(&gate, root, &paths, &["R"])? } else { Vec::new() };
    check(&paths, &sources)?;
    // The authorization may wait for a lock. Reject a swap before any further
    // path checks as well as binding each Git invocation to the open handles.
    crate::checkout::recheck_live_checkout(root, &checkout_token_before_discard)?;
    let (mut restore, mut added, mut untracked) = (Vec::new(), Vec::new(), Vec::new());
    for path in &paths {
        if in_head.contains(path.as_str()) {
            restore.push(path.as_str());
        } else if in_index.contains(path.as_str()) {
            added.push(path.as_str());
        } else if fs::symlink_metadata(root.join(path)).is_ok() {
            untracked.push(path.as_str());
        }
    }
    let count = restore.len() + added.len() + untracked.len();
    let restore = with_sources(restore.into_iter().map(str::to_owned).collect(), sources);
    let (added, untracked): (Vec<String>, Vec<String>) = (added.into_iter().map(str::to_owned).collect(), untracked.into_iter().map(str::to_owned).collect());
    for path in untracked {
        crate::checkout::in_checkout(root, |checkout| {
            checkout.unlink_workspace_file(Path::new(&path))
        })?;
    }
    for (command, list) in [
        (&["checkout", "--quiet", "HEAD"][..], restore),
        (&["rm", "--quiet", "--force"][..], added),
    ] {
        git_in_chunks(&gate, root, command, &list)?;
    }
    Ok(count)
}

/// The HEAD paths that `paths` were renamed (`R`) or copied (`C`) from in the index (records
/// with one of `codes` whose new path is named), so [`git_discard`] restores renamed sources
/// and an unstage resets them: the result is HEAD, not a staged delete. Lists only those
/// records (`diff --cached --diff-filter`), so a huge checkout's status never has to fit.
fn index_sources(gate: &Gate, root: &Path, paths: &[String], codes: &[&str]) -> Result<Vec<String>, String> {
    let filter = format!("--diff-filter={}", codes.concat());
    // No pathspec: rename detection pairs only paths inside it, and the old path is not named.
    let args = ["diff", "--cached", "--no-ext-diff", "--no-textconv", "--ignore-submodules=all", "--name-status", "-z", "-M", "-C", &filter, "HEAD", "--"];
    let output = checked(gate.git(root, &args, STATUS_LIMIT)?)?;
    if output.truncated {
        return Err("Git status exceeds the 1 MiB inspection limit".into());
    }
    let mut named = std::collections::HashSet::with_capacity(paths.len());
    for path in paths {
        named.insert(normalize_relative_path(path).map_err(str::to_owned)?);
    }
    let fields: Vec<String> = output.bytes.split(|byte| *byte == 0).map(|field| String::from_utf8_lossy(field).into_owned()).collect();
    // `-z --name-status`: `R100\0old\0new\0` per record.
    Ok(fields
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|record| codes.iter().any(|code| record[0].starts_with(code)) && named.contains(record[2].as_str()))
        .fold(Vec::new(), |sources, record| with_sources(sources, vec![record[1].clone()])))
}

/// Commit the index; the repository's hooks run unless `trust` is an untrusted phone
/// ([`Trust::hooks`]), which is refused first when the checkout's config could run a program.
pub fn git_commit(root: &Path, message: String, trust: Trust) -> Result<String, String> {
    let hooks = trust.hooks();
    if message.trim().is_empty() || message.len() > 16 * 1024 || message.contains('\0') {
        return Err("Commit message must contain 1–16,384 bytes of text".into());
    }
    require_repository(root)?;
    refuse_untrusted_programs_for(root, trust, "commit")?;
    if matches!(trust, Trust::Phone { .. }) {
        refuse_staged_hard_links(root, trust)?;
    }
    let output = checked(run_git_changing(root, &with_no_verify("commit", &["-m", &message], hooks), 16 * 1024, hooks)?)?;
    Ok(String::from_utf8_lossy(&output.bytes).trim().to_string())
}

/// The last `limit` non-merge commit subjects, newest first: the style a commit
/// message should match. A repository with no commits (or no readable history) has none.
pub fn git_recent_subjects(root: &Path, limit: usize) -> Vec<String> {
    let count = format!("-{}", limit.clamp(1, 200));
    let args = ["log", &count, "--no-merges", "--pretty=%s", "--no-color"];
    let Ok(output) = run_git_inspecting(root, &args, 8 * 1024, false) else {
        return Vec::new();
    };
    if !output.status.success() || output.stdout.truncated {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout.bytes)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Refuses a phone's commit while a staged path is [`hard_linked`] on disk now, naming it.
fn refuse_staged_hard_links(root: &Path, trust: Trust) -> Result<(), String> {
    let gate = Gate::read(root, trust)?;
    match changed_names(root, None, true, gate.prefix())?.into_iter().find(|name| hard_linked(&root.join(name))) {
        Some(name) => Err(hard_link_refused_named(&name, "commit")),
        None => Ok(()),
    }
}

// Rust canonical paths use the extended Windows prefix. Git rewrites that prefix
// into an invalid //?/ path when creating a linked worktree. Simplify only where
// doing so preserves Windows path semantics; keep canonical paths in storage.
fn git_path(path: &Path) -> &Path {
    #[cfg(windows)]
    { dunce::simplified(path) }
    #[cfg(not(windows))]
    { path }
}

/// The final branch name for a worktree request: validated and prefixed with the
/// app's namespace unless it already carries a known one.
pub fn worktree_branch_name(branch: &str) -> Result<String, String> {
    let branch = branch.trim();
    if branch.is_empty()
        || branch.len() > 120
        || branch.contains("..")
        || !branch
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-_".contains(&c))
    {
        return Err(
            "Use a branch name with letters, numbers, hyphens, underscores, and slashes".into(),
        );
    }
    // Keep explicitly named historical branches intact when creating worktrees.
    Ok(if branch.starts_with("pandacode/")
        || branch.starts_with("kingcode/")
        || branch.starts_with("codex/")
    {
        branch.to_string()
    } else {
        format!("pandacode/{branch}")
    })
}

fn ref_exists(gate: &Gate, root: &Path, reference: &str) -> Result<bool, String> {
    let output = gate.git(root, &["rev-parse", "--verify", "--quiet", reference], 8192)?;
    Ok(output.status.success())
}

fn valid_start_point(base: &str) -> bool {
    !base.is_empty()
        && base.len() <= 200
        && !base.contains("..")
        && !base.starts_with('-')
        && base
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-_.".contains(&c))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

#[cfg(test)]
pub fn create_worktree(root: &Path, branch: String) -> Result<PathBuf, String> {
    create_worktree_with(root, &branch, None, false).map(|worktree| worktree.path)
}

/// [`create_worktree_for`] for the desktop's own callers. Never call it from PandaConnect code
/// (a source test checks `remote/methods` and `remote/host.rs`).
pub fn create_worktree_with(root: &Path, branch: &str, base: Option<&str>, existing: bool) -> Result<Worktree, String> {
    create_worktree_for(root, branch, base, existing, Trust::Desktop)
}

/// Create a sibling checkout. `base` chooses the start point for a new branch;
/// `existing` checks out a branch that already exists instead of creating one. The checkout
/// runs smudge filters, so an untrusted phone's goes through [`Gate::change`].
pub fn create_worktree_for(
    root: &Path,
    branch: &str,
    base: Option<&str>,
    existing: bool,
    trust: Trust,
) -> Result<Worktree, String> {
    crate::checkout::with_any_mount(|| {
        crate::checkout::with_expected_checkout_lock(root, None, || {
            create_worktree_locked_for(root, branch, base, existing, trust)
        })
    })
}

/// The caller holds the checkout mutation lock and has revalidated its stored route.
pub(crate) fn create_worktree_locked_for(
    root: &Path,
    branch: &str,
    base: Option<&str>,
    existing: bool,
    trust: Trust,
) -> Result<Worktree, String> {
    let branch = worktree_branch_name(branch)?;
    with_verified_git(root, || {
        create_worktree_locked(root, branch, base, existing, trust)
    })
}

fn create_worktree_locked(
    root: &Path,
    branch: String,
    base: Option<&str>,
    existing: bool,
    trust: Trust,
) -> Result<Worktree, String> {
    require_repository(root)?;
    let gate = Gate::change(root, trust, "create a worktree")?;
    checked(gate.git(root, &["check-ref-format", "--branch", &branch], 8192)?)?;
    let branch_exists = ref_exists(&gate, root, &format!("refs/heads/{branch}"))?;
    if existing && !branch_exists {
        return Err(format!("Branch {branch} does not exist yet. Create it instead."));
    }
    if !existing && branch_exists {
        return Err(format!(
            "Branch {branch} already exists. Use the existing branch or choose another name."
        ));
    }
    let base = match base.map(str::trim).filter(|b| !b.is_empty()) {
        Some(base) if existing => {
            return Err(format!("{base} cannot be a start point for an existing branch."))
        }
        Some(base) => {
            if !valid_start_point(base) {
                return Err("Choose a valid branch to start from.".into());
            }
            if !ref_exists(&gate, root, &format!("{base}^{{commit}}"))? {
                return Err(format!("Start point {base} was not found."));
            }
            Some(base.to_string())
        }
        None => None,
    };
    let parent = root.parent().ok_or("Project has no parent directory")?;
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Project name is not UTF-8")?;
    let directory = parent.join(format!("{name}-worktrees"));
    let ancestor = crate::checkout::open_checkout_dir(parent)?;
    let container_name = directory
        .file_name()
        .ok_or("Worktree container has no name")?;
    let container = match ancestor.create_child(container_name) {
        Ok(container) => container,
        Err(_) => ancestor.open_child(container_name)?,
    };
    ancestor.verify_child(&container)?;
    let destination = container.create_child(std::ffi::OsStr::new(&branch.replace('/', "-")))?;
    let destination_path = destination.canonical_path().to_owned();
    #[cfg(target_os = "linux")]
    let argument = {
        use std::os::fd::AsRawFd;
        format!("/proc/self/fd/{}", destination.child_cwd_fd().as_raw_fd())
    };
    #[cfg(all(unix, not(target_os = "linux")))]
    let argument = destination_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Worktree path is not UTF-8")?
        .to_owned();
    #[cfg(not(unix))]
    let argument = git_path(&destination_path)
        .to_str()
        .ok_or("Worktree path is not UTF-8")?
        .to_owned();
    let destination_text = argument.as_str();
    let mut args: Vec<&str> = vec!["worktree", "add"];
    if !existing {
        args.extend(["-b", &branch]);
    }
    args.extend(["--", destination_text]);
    if existing {
        args.push(&branch);
    } else if let Some(base) = &base {
        args.push(base);
    }
    WORKTREE_DESTINATIONS.with_borrow_mut(|stack| stack.push((container, destination)));
    struct DestinationScope;
    impl Drop for DestinationScope {
        fn drop(&mut self) {
            WORKTREE_DESTINATIONS.with_borrow_mut(|stack| stack.pop());
        }
    }
    let _destination = DestinationScope;
    checked(gate.git(root, &args, 16 * 1024)?)?;
    Ok(Worktree {
        path: destination_path,
        branch,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchList {
    pub current: String,
    pub branches: Vec<String>,
    /// The repository's main branch: origin's HEAD when known, else `main` or `master`; empty when neither exists.
    pub default_branch: String,
}

fn default_branch(gate: &Gate, root: &Path, branches: &[String]) -> String {
    let remote = gate.git(root, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"], 8192)
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout.bytes).trim().trim_start_matches("origin/").to_string())
        .unwrap_or_default();
    let found = [remote.as_str(), "main", "master"]
        .into_iter()
        .find(|name| !name.is_empty() && branches.iter().any(|branch| branch == name))
        .map(str::to_string);
    found.unwrap_or_default()
}

/// Reads a project file of at most `limit` bytes without following a final symlink
/// (`O_NOFOLLOW`) or blocking on a FIFO (`O_NONBLOCK`), and only when the opened handle is a
/// regular file; reads through `take(limit + 1)`, so a file that grows is still bounded
/// (Round 24). A missing file is `NotFound`; a symlink, FIFO, device or directory is
/// `InvalidInput`; an oversized file is `InvalidData`.
pub(crate) fn read_regular(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    read_bounded_file(path, limit, false)
}

/// [`read_regular`] that follows a symlink to a regular file (a symlinked `AGENTS.md` or a
/// dotfiles `~/.claude/CLAUDE.md`), for callers that never send the content anywhere; a link to
/// `/dev/zero` or a FIFO is still refused on the opened handle.
pub(crate) fn read_regular_target(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    read_bounded_file(path, limit, true)
}

fn read_bounded_file(path: &Path, limit: u64, follow: bool) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind};
    let not_regular = || Error::new(ErrorKind::InvalidInput, "not a regular file");
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(if follow { libc::O_NONBLOCK } else { libc::O_NOFOLLOW | libc::O_NONBLOCK });
    }
    #[cfg(not(unix))]
    if !follow && fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(not_regular());
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(e),
        // ELOOP: the final component is a symlink; ENXIO: a socket.
        Err(e) => return Err(Error::new(ErrorKind::InvalidInput, e)),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    let too_large = || Error::new(ErrorKind::InvalidData, "file too large");
    if meta.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The default branch of the remote a pull request opens in ([`crate::github_hub::base_remote`]):
/// its `refs/remotes/<remote>/HEAD`, so a fork checkout's phone pull request targets the
/// upstream's default, not `origin`'s (Round 24). None when that remote or ref is missing; the
/// branch need not exist locally, since it is the base repository's.
pub fn pull_base_default(root: &Path, trust: Trust) -> Option<String> {
    let remote = crate::github_hub::base_remote(root)?;
    remote_head(root, &remote, trust)
}

fn remote_head(root: &Path, remote: &str, trust: Trust) -> Option<String> {
    if remote.is_empty() || remote.starts_with('-') || remote.contains(['/', '\\', ' ', '\0']) || remote.contains("..") {
        return None;
    }
    let gate = Gate::read(root, trust).ok()?;
    let reference = format!("refs/remotes/{remote}/HEAD");
    let output = gate.git(root, &["symbolic-ref", "--quiet", "--short", &reference], 8192).ok().filter(|output| output.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout.bytes).trim().to_string();
    let branch = text.strip_prefix(&format!("{remote}/"))?.to_string();
    (!branch.is_empty() && !branch.starts_with('-')).then_some(branch)
}

/// Check out another local branch in this checkout. Only branches that exist locally are
/// accepted, so the name can never be read as an option; Git itself refuses a switch that
/// would overwrite uncommitted changes, and that message is returned as it is. The checkout
/// runs smudge filters, so an untrusted phone's goes through [`Gate::change`].
pub fn git_switch(root: &Path, branch: &str, trust: Trust) -> Result<BranchList, String> {
    with_verified_git(root, || {
        let list = git_branches(root, trust)?;
        if !list.branches.iter().any(|name| name == branch) {
            return Err(format!("There is no local branch named {branch}."));
        }
        if list.current != branch {
            let gate = Gate::change(root, trust, "switch branches")?;
            checked(gate.run(
                root,
                &["switch", branch],
                64 * 1024,
                Duration::from_secs(30),
            )?)?;
        }
        git_branches(root, trust)
    })
}

/// The checked-out branch, empty when HEAD is detached; an untrusted phone's through [`Gate::read`].
pub(crate) fn current_branch(root: &Path, trust: Trust) -> Result<String, String> {
    let gate = Gate::read(root, trust)?;
    inspection_branch(&gate, root, trust)
}

fn inspection_branch(gate: &Gate, root: &Path, trust: Trust) -> Result<String, String> {
    if repo_engine::eligible(trust) {
        if let Some(repo) = repo_engine::resolve(root) {
            return Ok(repo.branch_name);
        }
    }
    current_branch_in(gate, root)
}

fn current_branch_in(gate: &Gate, root: &Path) -> Result<String, String> {
    let output = gate.git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"], 8192)?;
    // A detached HEAD has no branch; that is a state, not a failure.
    Ok(if output.status.success() {
        String::from_utf8_lossy(&output.stdout.bytes).trim().to_string()
    } else {
        String::new()
    })
}

/// Local branches, most recently committed first, for choosing a start point. Sorting reads
/// every branch's commit, which a partial clone fetches lazily (through `core.sshCommand`), so
/// an untrusted phone's goes through [`Gate::read`].
pub fn git_branches(root: &Path, trust: Trust) -> Result<BranchList, String> {
    require_repository(root)?;
    let gate = Gate::read(root, trust)?;
    let output = checked(gate.git(
        root,
        &["for-each-ref", "--format=%(refname:short)", "--sort=-committerdate", "refs/heads/"],
        256 * 1024,
    )?)?;
    let branches: Vec<String> = String::from_utf8_lossy(&output.bytes)
        .lines()
        .filter(|line| !line.is_empty())
        .take(200)
        .map(str::to_string)
        .collect();
    Ok(BranchList {
        current: inspection_branch(&gate, root, trust)?,
        default_branch: default_branch(&gate, root, &branches),
        branches,
    })
}

#[derive(Debug, Default)]
struct WorktreeEntry {
    branch: Option<String>,
    prunable: bool,
    locked: bool,
}

/// The registered entry for a checkout, including one whose folder is gone.
fn worktree_entry(gate: &Gate, root: &Path, path: &Path) -> Result<Option<WorktreeEntry>, String> {
    let output = checked(gate.git(root, &["worktree", "list", "--porcelain"], 256 * 1024)?)?;
    let wanted = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = String::from_utf8_lossy(&output.bytes);
    for block in text.split("\n\n") {
        let mut entry = WorktreeEntry::default();
        let mut matches = false;
        for line in block.lines() {
            if let Some(listed) = line.strip_prefix("worktree ") {
                let listed = Path::new(listed);
                // Deleted checkouts cannot be canonicalized. Git reports ordinary
                // Windows paths while stored canonical paths retain the \\?\ prefix.
                matches = git_path(listed) == git_path(path)
                    || fs::canonicalize(listed).is_ok_and(|resolved| resolved == wanted);
            } else if let Some(reference) = line.strip_prefix("branch ") {
                entry.branch = Some(
                    reference
                        .strip_prefix("refs/heads/")
                        .unwrap_or(reference)
                        .to_string(),
                );
            } else if line == "locked" || line.starts_with("locked ") {
                entry.locked = true;
            } else if line.starts_with("prunable") {
                entry.prunable = true;
            }
        }
        if matches {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeStatus {
    pub exists: bool,
    pub branch: String,
    pub changes: u32,
    pub clean: bool,
    pub has_upstream: bool,
    pub ahead: u32,
    pub merged: bool,
}

/// Everything the cleanup offer needs in one round trip. Status runs clean filters and the
/// upstream/merge checks read commits a partial clone fetches lazily, so an untrusted phone's
/// calls go through [`Gate::read`] of each checkout.
pub fn worktree_status(
    main: &Path,
    path: &Path,
    stored_branch: Option<&str>,
    trust: Trust,
) -> Result<WorktreeStatus, String> {
    let exists = path.is_dir() && path.join(".git").is_file();
    if !exists {
        let branch = stored_branch
            .map(str::to_string)
            .or_else(|| Gate::read(main, trust).and_then(|gate| worktree_entry(&gate, main, path)).ok().flatten().and_then(|e| e.branch))
            .unwrap_or_default();
        return Ok(WorktreeStatus {
            exists: false,
            branch,
            changes: 0,
            clean: true,
            has_upstream: false,
            ahead: 0,
            merged: false,
        });
    }
    let in_path = Gate::read(path, trust)?;
    let in_main = Gate::read(main, trust)?;
    let mut branch = current_branch_in(&in_path, path)?;
    if branch.is_empty() {
        branch = stored_branch.unwrap_or_default().to_string();
    }
    let status = checked(in_path.git(path, &in_path.status_args(&["status", "--porcelain=v1", "-z", "--untracked-files=all"]), STATUS_LIMIT)?)?;
    let changes = status
        .bytes
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .count() as u32;
    let has_upstream = in_path.git(path, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], 8192)?.status.success();
    let ahead = if has_upstream {
        let output = checked(in_path.git(path, &["rev-list", "--count", "@{upstream}..HEAD"], 8192)?)?;
        String::from_utf8_lossy(&output.bytes)
            .trim()
            .parse()
            .unwrap_or(0)
    } else {
        0
    };
    let merged = !branch.is_empty() && in_main.git(main, &["merge-base", "--is-ancestor", &branch, "HEAD"], 8192)?.status.success();
    Ok(WorktreeStatus {
        exists: true,
        branch,
        changes,
        clean: changes == 0 || status.truncated,
        has_upstream,
        ahead,
        merged,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMerge {
    pub branch: String,
    pub target: String,
    /// Commits the target gained; 0 when it already had the branch's work.
    pub commits: u32,
    /// The branch the project checkout was on before it moved to the target.
    pub switched_from: Option<String>,
}

fn tracked_changes(gate: &Gate, root: &Path) -> Result<bool, String> {
    let status = checked(gate.git(root, &gate.status_args(&["status", "--porcelain=v1", "--untracked-files=no"]), STATUS_LIMIT)?)?;
    Ok(!status.bytes.is_empty())
}

/// Merge a worktree's committed branch into the repository's main branch, in the
/// project's own checkout. Refuses uncommitted work on either side, and a conflict
/// aborts the merge so neither checkout is left half-merged. Hooks as [`Trust::hooks`]; every
/// other call through [`Gate::change`] of its checkout.
#[cfg(test)]
pub fn merge_worktree(main: &Path, path: &Path, trust: Trust) -> Result<WorktreeMerge, String> {
    merge_worktree_for(main, path, trust, || Ok(()))
}

pub(crate) fn merge_worktree_for(
    main: &Path,
    path: &Path,
    trust: Trust,
    validate_route: impl Fn() -> Result<(), String>,
) -> Result<WorktreeMerge, String> {
    merge_worktree_with_hook(main, path, trust, validate_route, || {})
}

pub(crate) fn merge_worktree_with_hook(
    main: &Path,
    path: &Path,
    trust: Trust,
    validate_route: impl Fn() -> Result<(), String>,
    before_merge: impl FnOnce(),
) -> Result<WorktreeMerge, String> {
    let validate_route = || {
        let _route = crate::task_mode_gate::read();
        validate_route()
    };
    crate::checkout::with_any_mount(|| {
        crate::checkout::with_two_checkout_locks(main, path, || {
            validate_route()?;
            with_verified_git(main, || {
                with_verified_git(path, || {
                    merge_verified_worktree(main, path, trust, validate_route, before_merge)
                })
            })
        })
    })
}

fn merge_verified_worktree(
    main: &Path,
    path: &Path,
    trust: Trust,
    validate_route: impl Fn() -> Result<(), String>,
    before_merge: impl FnOnce(),
) -> Result<WorktreeMerge, String> {
    crate::checkout::with_project_worktree(main, path, |common, source_token| {
        let target_token = crate::checkout::checkout_token(main)?;
        let in_main = Gate::change(main, trust, "merge a worktree")?;
        let in_path = Gate::change(path, trust, "merge a worktree")?;
        crate::design::with_recovered_design(main, || {
            crate::design::with_recovered_design(path, || {
                merge_worktree_locked(main, path, trust, &in_main, &in_path, before_merge, || {
                    validate_route()?;
                    crate::checkout::recheck_live_checkout(main, &target_token)?;
                    crate::checkout::with_project_worktree(main, path, |current, token| {
                        if token != source_token
                            || !current.identity().same_directory(&common.identity())
                        {
                            return Err(crate::checkout::CHECKOUT_CHANGED.into());
                        }
                        Ok(())
                    })
                })
            })
        })
    })
}

fn merge_worktree_locked(
    main: &Path,
    path: &Path,
    trust: Trust,
    in_main: &Gate,
    in_path: &Gate,
    before_merge: impl FnOnce(),
    validate_source: impl Fn() -> Result<(), String>,
) -> Result<WorktreeMerge, String> {
    let hooks = trust.hooks();
    let branch = current_branch_in(in_path, path)?;
    if branch.is_empty() || branch.starts_with('-') {
        return Err("The worktree is not on a branch, so there is nothing to merge.".into());
    }
    let uncommitted = checked(in_path.git(path, &in_path.status_args(&["status", "--porcelain=v1", "--untracked-files=all"]), STATUS_LIMIT)?)?;
    if !uncommitted.bytes.is_empty() {
        return Err("The worktree has uncommitted changes. Commit or discard them first; only committed work is merged.".into());
    }
    let list = git_branches(main, trust)?;
    let target = list.default_branch.clone();
    if target.is_empty() {
        return Err("This repository has no main branch to merge into.".into());
    }
    if target == branch {
        return Err(format!("The worktree is already on {target}."));
    }
    if tracked_changes(in_main, main)? {
        return Err(format!("The project checkout has uncommitted changes. Commit or stash them there before merging into {target}."));
    }
    validate_source()?;
    let source = checked(in_path.git(path, &["rev-parse", "--verify", "HEAD^{commit}"], 8192)?)?;
    validate_source()?;
    let source = std::str::from_utf8(&source.bytes)
        .map_err(|_| crate::checkout::CHECKOUT_CHANGED)?
        .trim_ascii_end();
    if !matches!(source.len(), 40 | 64) || !source.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(crate::checkout::CHECKOUT_CHANGED.into());
    }
    let count = checked(in_main.git(
        main,
        &["rev-list", "--count", &format!("{target}..{source}")],
        8192,
    )?)?;
    let commits = String::from_utf8_lossy(&count.bytes).trim().parse().unwrap_or(0);
    let switched_from = (list.current != target).then(|| list.current.clone());
    if switched_from.is_some() || commits > 0 {
        validate_source()?;
    }
    if switched_from.is_some() {
        checked(in_main.git(main, &["switch", &target], 64 * 1024)?)?;
    }
    if commits > 0 {
        let message = format!("Merge branch '{branch}'");
        let args = with_no_verify("merge", &["--no-edit", "-m", &message, source], hooks);
        before_merge();
        let merged = run_git_changing(main, &args, 64 * 1024, hooks)?;
        if !merged.status.success() {
            let conflicts = in_main.git(main, &["diff", "--name-only", "--diff-filter=U"], 64 * 1024)
                .map(|output| String::from_utf8_lossy(&output.stdout.bytes).lines().map(str::to_string).collect::<Vec<_>>())
                .unwrap_or_default();
            let _ = in_main.git(main, &["merge", "--abort"], 8192);
            if let Some(previous) = switched_from.as_deref().filter(|name| !name.is_empty()) {
                let _ = in_main.git(main, &["switch", previous], 64 * 1024);
            }
            return Err(if conflicts.is_empty() {
                checked(merged).err().unwrap_or_else(|| "Git could not merge the branch.".into())
            } else {
                format!(
                    "Merging {branch} into {target} conflicts in {}. Nothing was changed; merge {target} into the worktree, resolve it there, and try again.",
                    conflicts.join(", ")
                )
            });
        }
    }
    Ok(WorktreeMerge { branch, target, commits, switched_from })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoval {
    pub removed: bool,
    pub branch: String,
    pub branch_deleted: bool,
    pub note: String,
}

/// [`remove_worktree_for`] for the desktop's own callers. Never call it from PandaConnect code
/// (a source test checks `remote/methods` and `remote/host.rs`).
#[cfg_attr(not(test), allow(dead_code))] // read by tests and docs only
pub fn remove_worktree(main: &Path, path: &Path, stored_branch: Option<&str>, delete_branch: bool) -> Result<WorktreeRemoval, String> {
    remove_worktree_for(main, path, stored_branch, delete_branch, Trust::Desktop)
}

/// Remove a checkout without force: Git refuses when work would be lost. `worktree remove`
/// runs a status (clean filters) in the checkout and `branch -d` reads commits, so an untrusted
/// phone's calls go through [`Gate::change`].
pub fn remove_worktree_for(
    main: &Path,
    path: &Path,
    stored_branch: Option<&str>,
    delete_branch: bool,
    trust: Trust,
) -> Result<WorktreeRemoval, String> {
    if path == main {
        return Err("The main checkout cannot be removed.".into());
    }
    with_verified_git(main, || {
        crate::checkout::with_checkout_removal_lock(
            main,
            path,
            |present| {
                require_repository(main)?;
                let gate = Gate::change(main, trust, "remove a worktree")?;
                let entry = worktree_entry(&gate, main, path)?;
                if present {
                    if entry.is_none() {
                        return Err("This folder is not a worktree of the project.".into());
                    }
                    crate::checkout::with_project_worktree(main, path, |_, _| {
                        // Worktree-local configuration is only read from inside the worktree.
                        with_verified_git(path, || Gate::change(path, trust, "remove a worktree"))
                    })?;
                }
                Ok((gate, entry))
            },
            |present, (gate, entry)| {
                remove_worktree_locked(
                    main,
                    path,
                    stored_branch,
                    delete_branch,
                    &gate,
                    present,
                    entry,
                )
            },
        )
    })
}

fn remove_worktree_locked(
    main: &Path,
    path: &Path,
    stored_branch: Option<&str>,
    delete_branch: bool,
    gate: &Gate,
    present: bool,
    entry: Option<WorktreeEntry>,
) -> Result<WorktreeRemoval, String> {
    let branch = stored_branch
        .map(str::to_string)
        .or_else(|| entry.as_ref().and_then(|e| e.branch.clone()))
        .unwrap_or_default();
    if present {
        if entry.as_ref().is_some_and(|entry| entry.locked) {
            return Err("The worktree is locked. Unlock it before removing it.".into());
        }
        with_verified_git(path, || {
            let status = checked(gate.git(
                path,
                &["status", "--porcelain", "--untracked-files=all"],
                STATUS_LIMIT,
            )?)?;
            if !status.bytes.trim_ascii().is_empty() {
                return Err(
                    "The worktree has uncommitted changes. Commit or discard them first.".into(),
                );
            }
            let parent =
                crate::checkout::open_checkout_dir(path.parent().ok_or("Worktree has no parent")?)?;
            crate::checkout::in_checkout(path, |checkout| parent.remove_child_tree(checkout))
        })?;
    }
    checked(gate.git(main, &["worktree", "prune"], 16 * 1024)?)?;
    let mut note = String::new();
    let mut branch_deleted = false;
    if delete_branch && !branch.is_empty() {
        match checked(gate.git(main, &["branch", "-d", &branch], 16 * 1024)?) {
            Ok(_) => branch_deleted = true,
            Err(message) => {
                note = format!(
                    "Branch {branch} was kept: {}",
                    message.lines().next().unwrap_or("it is not fully merged")
                );
            }
        }
    }
    Ok(WorktreeRemoval {
        removed: present,
        branch,
        branch_deleted,
        note,
    })
}

/// Check the branch out again at the same path after its folder disappeared.
pub fn recreate_worktree(
    main: &Path,
    path: &Path,
    stored_branch: Option<&str>,
) -> Result<PathBuf, String> {
    crate::checkout::with_any_mount(|| {
        crate::checkout::with_expected_checkout_lock(main, None, || {
            with_verified_git(main, || recreate_worktree_locked(main, path, stored_branch))
        })
    })
}

fn recreate_worktree_locked(
    main: &Path,
    path: &Path,
    stored_branch: Option<&str>,
) -> Result<PathBuf, String> {
    require_repository(main)?;
    if path.exists() {
        return Err("The worktree folder already exists.".into());
    }
    let gate = Gate::Open;
    let entry = worktree_entry(&gate, main, path)?;
    let branch = stored_branch
        .map(str::to_string)
        .or_else(|| entry.and_then(|e| e.branch))
        .ok_or("The worktree's branch is unknown; create a new worktree instead.")?;
    if !ref_exists(&gate, main, &format!("refs/heads/{branch}"))? {
        return Err(format!("Branch {branch} no longer exists; create a new worktree instead."));
    }
    checked(run_git(main, &["worktree", "prune"], 16 * 1024, false)?)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let path_text = git_path(path).to_str().ok_or("Worktree path is not UTF-8")?;
    checked(run_git(
        main,
        &["worktree", "add", "--", path_text, &branch],
        16 * 1024,
        false,
    )?)?;
    fs::canonicalize(path).map_err(|e| e.to_string())
}

/// Publish the checkout's branch to its remote, creating the upstream link. The pre-push hook
/// runs as [`Trust::hooks`] says; an untrusted phone's push is refused first when the
/// checkout's config could run a program, and its other calls go through [`Gate::change`].
pub fn git_push(root: &Path, trust: Trust) -> Result<String, String> {
    let hooks = trust.hooks();
    require_repository(root)?;
    let gate = Gate::change(root, trust, "push")?;
    let branch = current_branch_in(&gate, root)?;
    if branch.is_empty() {
        return Err("Check out a branch before pushing.".into());
    }
    let remotes = checked(gate.git(root, &["remote"], 8192)?)?;
    let remotes = String::from_utf8_lossy(&remotes.bytes);
    let remote = remotes
        .lines()
        .find(|name| *name == "origin")
        .or_else(|| remotes.lines().next())
        .ok_or("Add a Git remote before pushing.")?
        .to_string();
    let refspec = format!("{branch}:{branch}");
    let output = run_git_with(
        root,
        &with_skipped_submodules(&with_no_verify("push", &["--set-upstream", &remote, &refspec], hooks), hooks),
        64 * 1024,
        hooks == Hooks::Run,
        untrusted_for(hooks, Untrusted::Network),
        Duration::from_secs(180),
    )?;
    let combined = String::from_utf8_lossy(&output.stderr.bytes).trim().to_string();
    if !output.status.success() {
        return Err(if combined.is_empty() {
            "Git push failed".into()
        } else {
            combined
        });
    }
    Ok(combined)
}

/// Resolve app-created sibling chains to a registered main checkout. Every link
/// must use the historical layout and belong to the same Git common directory.
pub fn legacy_worktree_parent(path: &Path, registered: &[PathBuf]) -> Option<PathBuf> {
    let mut checkout = path.canonicalize().ok()?;
    let common = linked_worktree_common(&checkout)?;
    // Bound filesystem/Git discovery for malformed or unusually deep layouts.
    for _ in 0..16 {
        let leaf = checkout.file_name()?.to_str()?;
        // Existing installations may still have either historical prefix on disk.
        if !leaf.starts_with("pandacode-")
            && !leaf.starts_with("kingcode-")
            && !leaf.starts_with("codex-")
        {
            return None;
        }
        let container = checkout.parent()?;
        let name = container
            .file_name()?
            .to_str()?
            .strip_suffix("-worktrees")?;
        let parent = container.parent()?.join(name).canonicalize().ok()?;
        if registered.contains(&parent) && parent.join(".git").is_dir() {
            return (common == parent.join(".git").canonicalize().ok()?).then_some(parent);
        }
        // A v4 upgrade may already have folded the intermediate project into
        // its repository. Its on-disk checkout still proves the original chain.
        if linked_worktree_common(&parent)? != common {
            return None;
        }
        checkout = parent;
    }
    None
}

fn linked_worktree_common(path: &Path) -> Option<PathBuf> {
    if !fs::symlink_metadata(path.join(".git")).ok()?.is_file() {
        return None;
    }
    let common = checked(
        run_git(
            path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            8192,
            false,
        )
        .ok()?,
    )
    .ok()?;
    if common.truncated {
        return None;
    }
    fs::canonicalize(
        std::str::from_utf8(&common.bytes)
            .ok()?
            .trim_end_matches('\n'),
    )
    .ok()
}

/// Directory entries one listing reads; a larger folder shows a partial listing.
const LIST_ENTRIES: usize = 200_000;
/// Symlinks one listing resolves; the listing shows 500 rows, so more could never all appear.
const LIST_LINK_CHECKS: usize = 2_000;

pub fn list_files(root: &Path, path: Option<String>) -> Result<Vec<FileEntry>, String> {
    list_directory(root, path, LIST_ENTRIES, LIST_LINK_CHECKS)
}

fn list_directory(
    root: &Path,
    path: Option<String>,
    entries: usize,
    mut link_checks: usize,
) -> Result<Vec<FileEntry>, String> {
    let directory = match path.as_deref() {
        None | Some("") => root.to_path_buf(),
        Some(path) => scoped_path(root, path)?,
    };
    // Retain only the first 500 sorted entries even in very large directories.
    let mut names = BinaryHeap::new();
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())?.take(entries) {
        let entry = entry.map_err(|e| e.to_string())?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name == ".git" {
            continue;
        }
        let relative_path = entry.path();
        let relative_path = relative_path
            .strip_prefix(root)
            .map_err(|_| "Path is outside project")?;
        let relative = relative_path
            .components()
            .map(|part| part.as_os_str().to_str().ok_or("Filename is not UTF-8"))
            .collect::<Result<Vec<_>, _>>()?
            .join("/");
        // Entries can disappear during enumeration.
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("Cannot inspect {relative}: {e}")),
        };
        // Only a link can leave the already verified folder. Resolving every entry opens a
        // handle per file on Windows, which security software and cloud drives make slow.
        let is_dir = if kind.is_symlink() {
            if link_checks == 0 {
                continue;
            }
            link_checks -= 1;
            match resolve_scoped_path(root, &relative) {
                Ok(target) => target.is_dir(),
                Err(PathError::Rejected(_)) => continue,
                // Dangling links are omitted too.
                Err(PathError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("Cannot inspect {relative}: {error}")),
            }
        } else {
            kind.is_dir()
        };
        names.push((!is_dir, name, relative));
        if names.len() > 500 {
            names.pop();
        }
    }
    Ok(names
        .into_sorted_vec()
        .into_iter()
        .map(|(file, name, path)| FileEntry {
            name,
            path,
            is_dir: !file,
        })
        .collect())
}

/// Largest image an agent's question may show inline.
const IMAGE_LIMIT: u64 = 8 * 1024 * 1024;

/// An image in the workspace as a `data:` URL, so an agent's question can show it inline.
/// Only image types, only inside the project, and bounded in size.
pub fn image_data_url(
    root: &Path,
    path: &str,
    expected_checkout: Option<&str>,
) -> Result<String, String> {
    use base64::Engine;
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err("Invalid project path".into());
    }
    let relative = Path::new(path);
    if relative.components().any(|part| match part {
        Component::Normal(name) => name.eq_ignore_ascii_case(".git"),
        Component::CurDir => false,
        _ => true,
    }) {
        return Err("The image path must stay inside the workspace.".into());
    }
    let mime = match relative
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => return Err("Only PNG, JPEG, GIF and WebP images can be shown".into()),
    };
    crate::checkout::with_expected_checkout_read_lock(root, expected_checkout, || {
        crate::checkout::in_checkout(root, |checkout| {
            let token = crate::checkout::checkout_token(root)?;
            let expected = expected_checkout.unwrap_or(&token);
            crate::checkout::recheck_live_checkout(root, expected)?;
            let file = open_workspace_image(checkout, root, relative).map_err(|e| e.to_string())?;
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() > IMAGE_LIMIT {
                return Err("The image is missing or larger than 8 MB".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if metadata.nlink() != 1 {
                    return Err("Workspace images must have a single file link.".into());
                }
            }
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawHandle;
                use windows::Win32::{
                    Foundation::HANDLE,
                    Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
                };

                let mut info = BY_HANDLE_FILE_INFORMATION::default();
                unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
                    .map_err(|error| error.to_string())?;
                if info.nNumberOfLinks != 1 {
                    return Err("Workspace images must have a single file link.".into());
                }
            }
            let mut bytes = Vec::new();
            file.take(IMAGE_LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > IMAGE_LIMIT {
                return Err("The image is missing or larger than 8 MB".into());
            }
            let sniffed = crate::tool_images::validate_raster_bytes(&bytes, Some(mime))?;
            let data = format!(
                "data:{sniffed};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            );
            crate::checkout::recheck_live_checkout(root, expected)?;
            Ok(data)
        })
    })
}

#[cfg(unix)]
fn open_workspace_image(
    checkout: &crate::checkout::CheckoutDir,
    _root: &Path,
    relative: &Path,
) -> std::io::Result<File> {
    use std::os::fd::{AsFd, AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    let mut parent: Option<File> = None;
    let mut components = relative.iter().peekable();
    while let Some(component) = components.next() {
        let name = std::ffi::CString::new(component.as_bytes())?;
        let directory = components.peek().is_some();
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | libc::O_NOCTTY
            | if directory { libc::O_DIRECTORY } else { 0 };
        let fd = parent
            .as_ref()
            .map_or_else(|| checkout.child_cwd_fd(), AsFd::as_fd);
        if directory {
            parent = Some(File::from(crate::tool_images::open_local_directory_at(
                fd.as_raw_fd(),
                &name,
            )?));
            continue;
        }
        let raw = unsafe { libc::openat(fd.as_raw_fd(), name.as_ptr(), flags) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(raw) };
        if !directory {
            return Ok(file);
        }
        parent = Some(file);
    }
    Err(std::io::ErrorKind::InvalidInput.into())
}

#[cfg(windows)]
fn open_workspace_image(
    checkout: &crate::checkout::CheckoutDir,
    _root: &Path,
    relative: &Path,
) -> std::io::Result<File> {
    use std::os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let pin = |path: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
    };
    let mut path = checkout.canonical_path().to_owned();
    let mut parents = Vec::new();
    let mut components = relative.iter().peekable();
    while let Some(component) = components.next() {
        if component
            .encode_wide()
            .any(|unit| unit == u16::from(b':') || unit == 0)
        {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        path.push(component);
        let directory = components.peek().is_some();
        // Deny delete sharing so an already verified ancestor cannot be replaced
        // while its child is opened. CheckoutDir pins the root and its ancestors.
        let file = pin(&path)?;
        let metadata = file.metadata()?;
        let resolved = crate::checkout::CheckoutDir::windows_final_path(&file)?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || (directory && !metadata.is_dir())
            || resolved
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
        {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        if !directory {
            return Ok(file);
        }
        parents.push(file);
    }
    Err(std::io::ErrorKind::InvalidInput.into())
}

#[cfg(not(any(unix, windows)))]
fn open_workspace_image(
    _checkout: &crate::checkout::CheckoutDir,
    _root: &Path,
    _relative: &Path,
) -> std::io::Result<File> {
    Err(std::io::ErrorKind::Unsupported.into())
}

fn parse_read_parts(value: &str) -> Result<Vec<std::ffi::OsString>, String> {
    if value.is_empty() || value.len() > 4096 || value.contains('\0') {
        return Err("Invalid project path".into());
    }
    let mut parts = Vec::new();
    for part in Path::new(value).components() {
        match part {
            Component::Normal(name)
                if !name
                    .to_str()
                    .is_some_and(|segment| segment.eq_ignore_ascii_case(".git")) =>
            {
                parts.push(name.to_os_string());
            }
            Component::CurDir => {}
            _ => return Err("Path must stay inside the project".into()),
        }
    }
    if parts.is_empty() {
        return Err("Invalid project path".into());
    }
    Ok(parts)
}

#[cfg(not(unix))]
fn open_readable_file_non_unix(
    root: &Path,
    parts: &[std::ffi::OsString],
    target: &Path,
) -> Result<File, String> {
    let mut cursor = target;
    while cursor != root {
        let meta = fs::symlink_metadata(cursor).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&meta) {
            return Err(explorer::SYMLINK.into());
        }
        cursor = cursor.parent().ok_or("Path must stay inside the project")?;
    }
    let leaf_meta = fs::symlink_metadata(target).map_err(|e| e.to_string())?;
    if is_symlink_or_reparse(&leaf_meta) {
        return Err(explorer::SYMLINK.into());
    }
    if !leaf_meta.is_file() {
        return Err("Only regular text files can be previewed".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        let mut current = root.to_path_buf();
        let mut parents = Vec::new();
        let mut iter = parts.iter().peekable();
        while let Some(part) = iter.next() {
            if part
                .encode_wide()
                .any(|unit| unit == u16::from(b':') || unit == 0)
            {
                return Err("Invalid project path".into());
            }
            current.push(part);
            let directory = iter.peek().is_some();
            // Deny delete sharing while walking ancestors so no verified segment can be swapped.
            let handle = fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
                .open(&current)
                .map_err(|e| e.to_string())?;
            let meta = handle.metadata().map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) {
                return Err(explorer::SYMLINK.into());
            }
            let resolved = crate::checkout::CheckoutDir::windows_final_path(&handle)
                .map_err(|e| e.to_string())?;
            if !resolved.starts_with(root) || explorer::path_has_git_component(&resolved) {
                return Err("Path must stay inside the project".into());
            }
            if directory {
                if !meta.is_dir() {
                    return Err("Only regular text files can be previewed".into());
                }
                parents.push(handle);
            } else {
                if !meta.is_file() {
                    return Err("Only regular text files can be previewed".into());
                }
                return Ok(handle);
            }
        }
        Err("Only regular text files can be previewed".into())
    }
    #[cfg(not(windows))]
    {
        let _ = parts;
        File::open(target).map_err(|e| e.to_string())
    }
}

pub fn read_file(root: &Path, path: String) -> Result<String, String> {
    let parts = parse_read_parts(&path)?;
    let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let mut target = root.clone();
    for part in &parts {
        target.push(part);
    }
    refuse_design_doc_symlink(&root, &target)?;
    #[cfg(unix)]
    let file = explorer::open_readable_file(&root, parts)?;
    #[cfg(not(unix))]
    let file = open_readable_file_non_unix(&root, &parts, &target)?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("Only regular text files can be previewed".into());
    }
    if metadata.len() > FILE_LIMIT as u64 {
        return Err("File exceeds the 128 KiB preview limit".into());
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > FILE_LIMIT {
        return Err("File exceeds the 128 KiB preview limit".into());
    }
    if bytes.contains(&0) {
        return Err("Binary files cannot be previewed as text".into());
    }
    String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".into())
}

/// Largest PDF, Word, spreadsheet or image file the viewer will open.
const DOCUMENT_LIMIT: u64 = 64 * 1024 * 1024;

/// The bytes of a PDF, Word, spreadsheet or image file for the viewer, which renders it in the window.
/// Only those types, only inside the project, and bounded in size.
pub fn read_document_bytes(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    let parts = parse_read_parts(path)?;
    let root_canon = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let target = scoped_path(&root_canon, path)?;
    // A link named report.pdf must not reach another kind of file, such as .git/config.
    let resolved = fs::canonicalize(&target).map_err(|e| e.to_string())?;
    let document = |file: &Path| {
        let extension = file.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        matches!(extension.as_deref(), Some("pdf" | "docx" | "xlsx" | "xlsm" | "xls" | "ods" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "ico" | "svg"))
    };
    let in_git = !resolved.starts_with(&root_canon) || explorer::path_has_git_component(&resolved);
    if !document(&target) || !document(&resolved) || in_git {
        return Err("Only PDF, Word (.docx), spreadsheet and image files can be shown".into());
    }
    #[cfg(unix)]
    let file = explorer::open_readable_file_with(&root_canon, parts, |leaf| {
        if document(Path::new(leaf)) {
            Ok(())
        } else {
            Err("Only PDF, Word (.docx), spreadsheet and image files can be shown".into())
        }
    })?;
    #[cfg(not(unix))]
    let file = open_readable_file_non_unix(&root_canon, &parts, &target)?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > DOCUMENT_LIMIT {
        return Err("The file is missing or larger than 64 MB".into());
    }
    let mut bytes = Vec::new();
    file.take(DOCUMENT_LIMIT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > DOCUMENT_LIMIT {
        return Err("The file is missing or larger than 64 MB".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_cache_evicts_oldest_even_when_all_200_roots_are_fresh() {
        let mut verified = HashMap::new();
        let start = Instant::now();
        for i in 0..200 {
            let now = start + Duration::from_millis(i);
            let root = PathBuf::from(format!("root-{i}"));
            verification_entry(&mut verified, &root, now).git = Some(now);
            assert!(verified.len() <= 128);
        }
        assert_eq!(verified.len(), 128);
        for i in 72..200 {
            assert!(verified.contains_key(Path::new(&format!("root-{i}"))));
        }
        // Inspector reuse at capacity preserves the original proof timestamp.
        let now = start + Duration::from_millis(200);
        let entry = verification_entry(&mut verified, Path::new("root-72"), now);
        assert_eq!(entry.git, Some(start + Duration::from_millis(72)));
        assert_eq!(verified.len(), 128);
        verification_entry(&mut verified, Path::new("snapshot"), now);
        assert!(!verified.contains_key(Path::new("root-73")));
        assert_eq!(verified.len(), 128);
    }

    #[test]
    fn refusal_cache_prunes_expired_roots_and_evicts_oldest_at_capacity() {
        let mut refused = HashMap::new();
        let start = Instant::now();
        for i in 0..200 {
            let root = PathBuf::from(format!("root-{i}"));
            remember_refusal(&mut refused, &root, "denied", start + Duration::from_millis(i));
            assert!(refused.len() <= 128);
        }
        assert_eq!(refused.len(), 128);
        for i in 72..200 {
            assert!(refused.contains_key(Path::new(&format!("root-{i}"))));
        }
        let refresh = start + Duration::from_millis(200);
        remember_refusal(&mut refused, Path::new("root-72"), "again", refresh);
        assert_eq!(refused.len(), 128);
        remember_refusal(&mut refused, Path::new("extra"), "denied", refresh);
        assert!(!refused.contains_key(Path::new("root-73")));
        assert_eq!(refused[Path::new("root-72")].1, "again");
        remember_refusal(&mut refused, Path::new("fresh"), "denied", refresh + REPOSITORY_TTL);
        assert_eq!(refused.len(), 1);
        assert!(refused.contains_key(Path::new("fresh")));
    }

    /// A refused isolated read is answered from memory while Git still runs isolated, without
    /// forgetting the repository; an attended call or any other failure asks Git again.
    #[test]
    fn a_refused_isolated_read_is_remembered_not_forgotten() {
        let root = std::env::temp_dir().join(format!("refused-{}", uuid::Uuid::new_v4()));
        let refusal = "pandacode: refused to start git isolated: denied".to_owned();
        remember_git_root(&root);
        crate::disclaim::set_computer_use(Some(true));
        let isolated = crate::disclaim::launching_as(true, || {
            settle_read::<()>(&root, &Err(refusal.clone()));
            (refused_lately(&root), git_status(&root, Trust::Desktop).err())
        });
        let attended = crate::disclaim::launching_as(false, || refused_lately(&root));
        if cfg!(target_os = "macos") {
            assert_eq!(isolated, (Some(refusal.clone()), Some(refusal.clone())), "answered without spawning Git");
            assert!(verified_repositories().lock().unwrap().contains_key(&root), "nothing about the repository changed");
        } else {
            assert_eq!(isolated.0, None, "nothing runs isolated off macOS");
        }
        assert_eq!(attended, None, "an attended call asks Git again");
        // Any other failure may mean the repository is gone.
        crate::disclaim::launching_as(true, || settle_read::<()>(&root, &Err("fatal: bad object".into())));
        crate::disclaim::set_computer_use(None);
        assert!(!verified_repositories().lock().unwrap().contains_key(&root));
        refused_repositories().lock().unwrap().remove(&root);
    }

    /// A refusal older than `REPOSITORY_TTL` is not served; a fresh one answers
    /// `git_diff_counted` without building a Git command.
    #[test]
    fn a_cached_refusal_expires_and_a_fresh_one_spawns_no_git() {
        let root = std::env::temp_dir().join(format!("refused-{}", uuid::Uuid::new_v4()));
        let refusal = "pandacode: refused to start git isolated: denied".to_owned();
        crate::disclaim::set_computer_use(Some(true));
        let stale = Instant::now().checked_sub(REPOSITORY_TTL + Duration::from_secs(1)).unwrap();
        refused_repositories().lock().unwrap().insert(root.clone(), (stale, refusal.clone()));
        let expired = crate::disclaim::launching_as(true, || refused_lately(&root));
        assert_eq!(expired, None, "an entry older than REPOSITORY_TTL is not served");
        refused_repositories().lock().unwrap().insert(root.clone(), (Instant::now(), refusal.clone()));
        let sentinel = vec![std::ffi::OsString::from("untouched")];
        LAST_GIT.with(|last| *last.borrow_mut() = sentinel.clone());
        let diff = crate::disclaim::launching_as(true, || git_diff_counted(&root, None, false, Trust::Desktop));
        crate::disclaim::set_computer_use(None);
        refused_repositories().lock().unwrap().remove(&root);
        if cfg!(target_os = "macos") {
            assert_eq!(diff, Err(refusal));
            assert_eq!(LAST_GIT.with(|last| last.borrow().clone()), sentinel, "no Git command was built");
        }
    }

    /// Only isolation's own refusal, or EPERM under a privacy-protected folder, is cached:
    /// EPERM elsewhere is a real permission error.
    #[test]
    fn only_refusals_isolation_caused_are_cached() {
        let home = PathBuf::from("/Users/someone");
        assert!(tcc_protected(&home.join("Documents/app"), Some(home.clone())));
        assert!(tcc_protected(&home.join("Desktop"), Some(home.clone())));
        assert!(tcc_protected(&home.join("Downloads/x/y"), Some(home.clone())));
        assert!(!tcc_protected(&home.join("code/app"), Some(home.clone())));
        assert!(!tcc_protected(&home.join("Documents-old/app"), Some(home.clone())));
        assert!(!tcc_protected(&home.join("Documents/app"), None));

        let elsewhere = std::env::temp_dir().join(format!("eperm-{}", uuid::Uuid::new_v4()));
        let eperm = "fatal: cannot open '.git/index': Operation not permitted";
        crate::disclaim::set_computer_use(Some(true));
        let (plain, own) = crate::disclaim::launching_as(true, || {
            settle_read::<()>(&elsewhere, &Err(eperm.into()));
            let plain = refused_lately(&elsewhere);
            (plain, isolation_refusal(&elsewhere, "pandacode: refused to start git isolated: denied"))
        });
        let off = isolation_refusal(&elsewhere, "pandacode: refused to start git isolated: denied");
        crate::disclaim::set_computer_use(None);
        assert_eq!(plain, None, "EPERM outside a protected folder is not cached");
        assert_eq!(own, cfg!(target_os = "macos"), "isolation's own refusal is");
        assert!(!off, "nothing is a refusal while isolation is off");
        if let Some(home) = dirs::home_dir() {
            let protected = home.join("Documents").join(format!("eperm-{}", uuid::Uuid::new_v4()));
            let cached = crate::disclaim::launching_as(true, || {
                crate::disclaim::set_computer_use(Some(true));
                let cached = isolation_refusal(&protected, eperm);
                crate::disclaim::set_computer_use(None);
                cached
            });
            assert_eq!(cached, cfg!(target_os = "macos"), "EPERM under ~/Documents is isolation's");
        }
    }
    use std::{fs, process::Command};

    #[cfg(windows)]
    #[test]
    fn windows_cleanup_kills_a_stalled_helper_at_its_deadline() {
        let mut child = Command::new("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let timeout = Duration::from_millis(100);
        wait_for_windows_cleanup(&mut child, start + timeout);
        assert!(
            start.elapsed() >= timeout,
            "fixture exited before the deadline"
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(!child.wait().unwrap().success());
    }

    #[cfg(unix)]
    #[test]
    fn guarded_process_reaps_the_child_after_cancellation() {
        let fixture = Fixture::new(false);
        let pid_file = fixture.root.join("pid");
        let mut command = Command::new("sh");
        command.args(["-c", "printf %s \"$$\" > \"$1\"; exec sleep 60", "fixture"]).arg(&pid_file);
        // The pid marker drives the cancel; the deadline is only a generous ceiling.
        let error = run_process_with_input_until(command, "Fixture", 1024, Instant::now() + Duration::from_secs(30), None, &|| {
            if fs::read_to_string(&pid_file).is_ok_and(|text| !text.is_empty()) {
                return Err("fixture canceled".into());
            }
            Ok(())
        }).err().unwrap();
        assert_eq!(error.message, "fixture canceled");
        let pid: i32 = fs::read_to_string(pid_file).unwrap().parse().unwrap();
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "the child was still alive");
    }

    #[cfg(unix)]
    #[test]
    fn guarded_process_keeps_output_printed_before_it_was_stopped() {
        let fixture = Fixture::new(false);
        let ready = fixture.root.join("ready");
        // The marker is written after both lines, so the stop always comes after them.
        let script = "printf 'step 1'; printf warn >&2; : > \"$1\"; exec sleep 30";
        let command = || {
            let mut command = Command::new("sh");
            command.args(["-c", script, "fixture"]).arg(&ready);
            command
        };
        let canceled = run_process_with_input_until(command(), "Fixture", 1024, Instant::now() + Duration::from_secs(20), None, &|| {
            if ready.exists() {
                return Err("fixture canceled".into());
            }
            Ok(())
        }).err().unwrap();
        assert_eq!(canceled.message, "fixture canceled");
        assert_eq!((canceled.stdout.bytes.as_slice(), canceled.stderr.bytes.as_slice()), (&b"step 1"[..], &b"warn"[..]));

        // At the deadline instead. Once the child runs, the guard holds the wait loop until the
        // marker says both lines were written, so a slow start cannot beat the deadline.
        fs::remove_file(&ready).unwrap();
        let start = Instant::now();
        let spawned = std::sync::atomic::AtomicBool::new(false);
        let deadlined = run_process_with_input_until(command(), "Fixture", 1024, start + Duration::from_secs(1), None, &|| {
            if spawned.swap(true, std::sync::atomic::Ordering::SeqCst) {
                while !ready.exists() && start.elapsed() < Duration::from_secs(30) {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            Ok(())
        }).err().unwrap();
        assert!(deadlined.message.contains("timed out"), "{}", deadlined.message);
        assert_eq!((deadlined.stdout.bytes.as_slice(), deadlined.stderr.bytes.as_slice()), (&b"step 1"[..], &b"warn"[..]));
        assert!(start.elapsed() < Duration::from_secs(30), "the 30 s sleep was not stopped");
    }

    #[cfg(unix)]
    #[test]
    fn guarded_process_keeps_a_finished_process_output_when_stopped_while_draining() {
        let fixture = Fixture::new(false);
        let pid_file = fixture.root.join("pid");
        // The leader exits; a background sleep keeps both pipes open, so the drain is waiting.
        let script = "printf out; printf err >&2; sleep 60 & printf %s \"$$\" > \"$1\"; exit 0";
        let mut command = Command::new("sh");
        command.args(["-c", script, "fixture"]).arg(&pid_file);
        let start = Instant::now();
        // Cancel only once the leader is reaped (a zombie still answers signal 0): after exit.
        let stopped = run_process_with_input_until(command, "Fixture", 1024, start + Duration::from_secs(30), None, &|| {
            let reaped = fs::read_to_string(&pid_file).ok().and_then(|text| text.parse::<i32>().ok()).is_some_and(|pid| unsafe { libc::kill(pid, 0) } != 0);
            if reaped { Err("fixture canceled".into()) } else { Ok(()) }
        }).err().unwrap();
        assert_eq!(stopped.message, "fixture canceled");
        assert_eq!((stopped.stdout.bytes.as_slice(), stopped.stderr.bytes.as_slice()), (&b"out"[..], &b"err"[..]));
        assert!(start.elapsed() < Duration::from_secs(30), "the background sleep was not stopped");
    }

    #[cfg(unix)]
    #[test]
    fn guarded_process_obeys_its_absolute_deadline() {
        let mut command = Command::new("sleep");
        command.arg("30");
        let start = Instant::now();
        let error = run_process_with_input_until(command, "Fixture", 1024, start + Duration::from_millis(100), None, &|| Ok(())).err().unwrap();
        assert!(error.message.contains("timed out"));
        // Far below the 30 s sleep, with room for a loaded machine.
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn run_process_drains_large_output_and_feeds_stdin() {
        let started = Instant::now();
        let mut flood = Command::new("sh");
        flood.args(["-c", "head -c 300000 /dev/zero; head -c 100000 /dev/zero >&2"]);
        let output = run_process(flood, "sh", 1 << 20, Duration::from_secs(20)).unwrap();
        assert!(output.status.success() && output.stdout.bytes.len() == 300_000);
        assert!(output.stderr.truncated && started.elapsed() < Duration::from_secs(10));
        let input = vec![b'x'; 200_000];
        let output = run_process_with_input(Command::new("cat"), "cat", 1 << 20, Duration::from_secs(20), Some(&input)).unwrap();
        assert!(output.status.success() && output.stdout.bytes == input);
        let mut sleeper = Command::new("sh");
        sleeper.args(["-c", "sleep 30"]);
        let err = run_process_with_input(sleeper, "sh", 1024, Duration::from_millis(200), None).err().unwrap();
        assert!(err.contains("timed out"));
    }

    const FIXTURE_GIT_CONFIG: [&str; 6] = [
        "-c", "core.hooksPath=/dev/null", "-c", "tag.gpgSign=false", "-c", "commit.gpgSign=false",
    ];

    struct Fixture {
        base: PathBuf,
        root: PathBuf,
    }
    impl Fixture {
        fn new(repo: bool) -> Self {
            let base =
                std::env::temp_dir().join(format!("pandacode-workspace-{}", uuid::Uuid::new_v4()));
            let root = base.join("project");
            fs::create_dir_all(&root).unwrap();
            let this = Self {
                base: fs::canonicalize(base).unwrap(),
                root: fs::canonicalize(root).unwrap(),
            };
            if repo {
                this.git(&["-c", "init.defaultObjectFormat=sha1", "init", "-b", "main"]);
                this.git(&["config", "user.name", "Workspace Tests"]);
                this.git(&["config", "user.email", "workspace@example.invalid"]);
                this.git(&["config", "commit.gpgSign", "false"]);
                this.git(&["commit", "--allow-empty", "-m", "Initial"]);
            }
            this
        }
        fn git_command(&self, mut command: Command) -> Command {
            // Git's environment can redirect writes even with an explicit -C.
            command.env_clear()
                .envs(std::env::vars_os().filter(|(key, _)| {
                    !key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_")
                }))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
                .args(FIXTURE_GIT_CONFIG)
                .arg("-C").arg(git_path(&self.root));
            command
        }
        fn git(&self, args: &[&str]) {
            let result = self.git_command(Command::new("git"))
                .args(args.iter().map(|arg| git_path(Path::new(arg))))
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        fn git_output(&self, args: &[&str]) -> String {
            let result = self.git_command(Command::new("git")).args(args).output().unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            String::from_utf8_lossy(&result.stdout).into_owned()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn fixture_git_ignores_redirected_git_dir() {
        let f = Fixture::new(true);
        let mut command = Command::new("git");
        command.env("GIT_DIR", f.base.join("wrong.git"));
        let output = f.git_command(command).args(["rev-parse", "--absolute-git-dir"]).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let dir = String::from_utf8(output.stdout).unwrap();
        assert_eq!(fs::canonicalize(dir.trim()).unwrap(), f.root.join(".git"));
        assert_eq!(f.git_output(&["rev-parse", "HEAD"]).trim().len(), 40);
    }

    #[test]
    fn repo_engine_matches_git_on_loose_packed_detached_and_linked_heads() {
        let f = Fixture::new(true);
        let compare = |root: &Path| {
            let repo = repo_engine::resolve(root).unwrap();
            let git = |args: &[&str]| {
                let args = [FIXTURE_GIT_CONFIG.as_slice(), args].concat();
                let out = run_git(root, &args, 8192, false).unwrap();
                out.status.success().then(|| String::from_utf8(out.stdout.bytes).unwrap().trim().to_owned())
            };
            assert_eq!(repo.repo_root, fs::canonicalize(git(&["rev-parse", "--show-toplevel"]).unwrap()).unwrap());
            assert_eq!(repo.common_dir_id, fs::canonicalize(git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).unwrap()).unwrap());
            assert_eq!(repo.head_oid, git(&["rev-parse", "HEAD"]).unwrap());
            assert_eq!(repo.head_ref, git(&["symbolic-ref", "--quiet", "HEAD"]));
            assert_eq!(repo.branch_name, git(&["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_default());
        };
        compare(&f.root);
        let start = Instant::now();
        for _ in 0..100 { std::hint::black_box(repo_engine::resolve(&f.root).unwrap()); }
        eprintln!("repo_engine mean lookup {:?}", start.elapsed() / 100);
        f.git(&["commit", "--allow-empty", "-m", "Advance HEAD"]);
        compare(&f.root);
        let linked = f.base.join("linked");
        f.git(&["worktree", "add", "-b", "topic/deep", linked.to_str().unwrap()]);
        compare(&linked);
        f.git(&["pack-refs", "--all", "--prune"]);
        compare(&f.root);
        compare(&linked);
        f.git(&["checkout", "--detach"]);
        compare(&f.root);
    }

    #[test]
    fn repo_engine_read_snapshot_never_authorizes_a_mutation() {
        let f = Fixture::new(true);
        git_status(&f.root, Trust::Desktop).unwrap();
        let proof = || verified_repositories().lock().unwrap().get(&f.root).unwrap().git;
        assert!(proof().is_none());
        require_repository(&f.root).unwrap();
        assert!(proof().is_some());
    }

    #[test]
    fn repo_engine_defers_to_git_for_ambiguous_or_exotic_metadata() {
        let f = Fixture::new(true);
        assert!(repo_engine::resolve(&f.root).is_some());
        f.git(&["tag", "main"]);
        assert!(repo_engine::resolve(&f.root).is_none());
        assert_eq!(current_branch(&f.root, Trust::Desktop).unwrap(), "heads/main");
        f.git(&["tag", "-d", "main"]);
        f.git(&["config", "extensions.refStorage", "reftable"]);
        assert!(repo_engine::resolve(&f.root).is_none());
        assert!(!repo_engine::eligible(Trust::phone(false)));
        with_verified_git(&f.root, || {
            assert!(!repo_engine::eligible(Trust::Desktop));
            Ok(())
        }).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn repo_engine_refuses_escaping_refs_and_symlinked_ancestors() {
        let f = Fixture::new(true);
        assert!(repo_engine::resolve(&f.root).is_some());
        let heads = f.root.join(".git/refs/heads");
        let moved = f.base.join("moved");
        fs::rename(&heads, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &heads).unwrap();
        assert!(repo_engine::resolve(&f.root).is_none());
        fs::write(f.root.join(".git/HEAD"), "ref: refs/heads/../../../moved/main\n").unwrap();
        assert!(repo_engine::resolve(&f.root).is_none());
    }

    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgba8(1, 1)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn workspace_images_are_scoped_typed_and_encoded() {
        use base64::Engine;
        let f = Fixture::new(false);
        let png = tiny_png();
        fs::create_dir(f.root.join("images")).unwrap();
        fs::write(f.root.join("images/chart.png"), &png).unwrap();
        fs::write(f.root.join("images/fake.png"), b"not-a-png").unwrap();
        fs::write(
            f.root.join("images/vector.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        )
        .unwrap();
        // PNG header declaring 20000x20000 pixels (exceeds 16384 side / 64 MP cap).
        let mut bomb = Vec::from(&b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"[..]);
        bomb.extend_from_slice(&20_000u32.to_be_bytes());
        bomb.extend_from_slice(&20_000u32.to_be_bytes());
        bomb.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        fs::write(f.root.join("images/bomb.png"), &bomb).unwrap();
        fs::write(f.root.join("notes.txt"), "hello").unwrap();
        fs::write(f.base.join("outside.png"), &png).unwrap();
        assert_eq!(
            image_data_url(&f.root, "images/chart.png", None).unwrap(),
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png)
            )
        );
        assert!(
            image_data_url(&f.root, "images/fake.png", None).is_err(),
            "spoofed PNG bytes must be rejected"
        );
        assert!(
            image_data_url(&f.root, "images/vector.svg", None).is_err(),
            "SVG images must be rejected"
        );
        assert!(
            image_data_url(&f.root, "images/bomb.png", None).is_err(),
            "decompression-bomb dimensions must be rejected"
        );
        assert!(
            image_data_url(&f.root, "notes.txt", None).is_err(),
            "not an image"
        );
        assert!(
            image_data_url(&f.root, "../outside.png", None).is_err(),
            "outside the project"
        );
        assert!(image_data_url(&f.root, "missing.png", None).is_err());
        fs::create_dir(f.root.join(".git")).unwrap();
        fs::write(f.root.join(".git/chart.png"), &png).unwrap();
        assert!(image_data_url(&f.root, ".git/chart.png", None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_image_rejects_symlink_components_and_hard_links() {
        let f = Fixture::new(false);
        let png = tiny_png();
        let outside = f.base.join("outside.png");
        fs::write(&outside, &png).unwrap();
        std::os::unix::fs::symlink(&outside, f.root.join("symlink.png")).unwrap();
        std::os::unix::fs::symlink(&f.base, f.root.join("linked")).unwrap();
        let local = f.root.join("local.png");
        fs::write(&local, &png).unwrap();
        std::os::unix::fs::symlink(&local, f.root.join("inside.png")).unwrap();
        fs::hard_link(&outside, f.root.join("hard.png")).unwrap();
        for path in [
            "symlink.png",
            "linked/outside.png",
            "inside.png",
            "hard.png",
        ] {
            assert!(image_data_url(&f.root, path, None).is_err(), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn workspace_image_rejects_windows_git_directories_by_opened_name() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetShortPathNameW};

        let fixture = Fixture::new(true);
        let root = &fixture.root;
        fs::create_dir_all(root.join("nested/.git")).unwrap();
        let checkout = crate::checkout::open_checkout_dir(root).unwrap();
        for relative in [Path::new(".git"), Path::new("nested/.git")] {
            let hidden = relative.join("hidden.png");
            fs::write(root.join(&hidden), b"hidden").unwrap();
            // Exercise the opened-name check directly even when short names
            // are disabled on this filesystem.
            let rejected = |path: &Path| {
                assert_eq!(
                    open_workspace_image(&checkout, root, path)
                        .unwrap_err()
                        .kind(),
                    std::io::ErrorKind::InvalidInput,
                    "{path:?}",
                );
            };
            rejected(&hidden);
            let directory = root.join(relative);
            let wide: Vec<_> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut short = [0u16; 32768];
            let written =
                unsafe { GetShortPathNameW(PCWSTR(wide.as_ptr()), Some(&mut short)) } as usize;
            if written > 0 && written < short.len() {
                let short = PathBuf::from(std::ffi::OsString::from_wide(&short[..written]));
                if let Some(alias) = short.file_name() {
                    rejected(&relative.with_file_name(alias).join("hidden.png"));
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn workspace_image_rejects_windows_hard_links() {
        let f = Fixture::new(false);
        let original = f.base.join("outside.png");
        let linked = f.root.join("linked.png");
        fs::write(&original, [137, 80, 78, 71]).unwrap();
        fs::hard_link(&original, &linked).unwrap();
        assert_eq!(
            image_data_url(&f.root, "linked.png", None).unwrap_err(),
            "Workspace images must have a single file link."
        );
        fs::remove_file(original).unwrap();
        assert!(image_data_url(&f.root, "linked.png", None).is_ok());
    }

    /// Round 11: a FIFO (or device) named like an image is refused before it is opened,
    /// which would otherwise block the phone's request until a writer appeared.
    #[cfg(unix)]
    #[test]
    fn fifos_named_like_images_or_documents_are_never_opened() {
        let f = Fixture::new(false);
        for name in ["x.png", "x.pdf"] {
            let status = Command::new("mkfifo").arg(f.root.join(name)).status().unwrap();
            assert!(status.success());
        }
        let (done, finished) = std::sync::mpsc::channel();
        let root = f.root.clone();
        std::thread::spawn(move || {
            let image = image_data_url(&root, "x.png", None);
            let document = read_document_bytes(&root, "x.pdf");
            let text = read_file(&root, "x.png".into());
            let _ = done.send((image, document, text));
        });
        let (image, document, text) = finished.recv_timeout(std::time::Duration::from_secs(5)).expect("a FIFO blocked the read");
        assert!(image.is_err());
        assert!(document.is_err());
        assert!(text.is_err());
    }

    #[test]
    fn document_bytes_are_scoped_typed_and_larger_than_text_previews() {
        let f = Fixture::new(false);
        let large = vec![7u8; FILE_LIMIT * 4];
        fs::write(f.root.join("Report.PDF"), &large).unwrap();
        fs::write(f.root.join("notes.txt"), "hello").unwrap();
        fs::write(f.base.join("outside.docx"), b"PK").unwrap();
        assert_eq!(read_document_bytes(&f.root, "Report.PDF").unwrap(), large, "beyond the 128 KiB text limit");
        assert!(read_document_bytes(&f.root, "notes.txt").is_err(), "not a document");
        assert!(read_document_bytes(&f.root, "../outside.docx").is_err(), "outside the project");
        assert!(read_document_bytes(&f.root, "missing.xlsx").is_err());
        #[cfg(unix)]
        {
            fs::create_dir_all(f.root.join(".git")).unwrap();
            fs::write(f.root.join(".git/config"), "[core]").unwrap();
            std::os::unix::fs::symlink(f.root.join(".git/config"), f.root.join("disguised.pdf")).unwrap();
            std::os::unix::fs::symlink(f.root.join("notes.txt"), f.root.join("notes.pdf")).unwrap();
            assert!(read_document_bytes(&f.root, "disguised.pdf").is_err(), "a link into .git");
            assert!(read_document_bytes(&f.root, "notes.pdf").is_err(), "a link to a non-document");
        }
    }

    #[test]
    fn read_document_bytes_rejects_git_components_case_insensitively() {
        for git_dir in [".GIT", ".Git"] {
            let f = Fixture::new(false);
            fs::create_dir_all(f.root.join(git_dir)).unwrap();
            fs::write(f.root.join(git_dir).join("report.pdf"), b"%PDF-1.4").unwrap();
            assert!(
                read_document_bytes(&f.root, &format!("{git_dir}/report.pdf")).is_err(),
                "direct {git_dir}/report.pdf must be rejected"
            );
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(
                    f.root.join(git_dir).join("report.pdf"),
                    f.root.join("disguised.pdf"),
                )
                .unwrap();
                assert!(
                    read_document_bytes(&f.root, "disguised.pdf").is_err(),
                    "symlink into {git_dir}/report.pdf must be rejected"
                );
            }
        }
    }

    #[test]
    fn file_reads_are_scoped_and_bounded() {
        let f = Fixture::new(false);
        fs::write(f.root.join("notes.txt"), "hello").unwrap();
        fs::write(f.base.join("outside.txt"), "private").unwrap();
        assert_eq!(read_file(&f.root, "notes.txt".into()).unwrap(), "hello");
        assert!(read_file(&f.root, "../outside.txt".into()).is_err());
        assert!(read_file(&f.root, f.base.join("outside.txt").display().to_string()).is_err());
        fs::write(f.root.join("large.txt"), vec![b'x'; 128 * 1024 + 1]).unwrap();
        assert!(read_file(&f.root, "large.txt".into()).is_err());
        fs::write(f.root.join("binary.bin"), [0, 1, 2]).unwrap();
        assert!(read_file(&f.root, "binary.bin".into()).is_err());
        assert!(read_file(&f.root, ".".into()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_escape_project() {
        let f = Fixture::new(true);
        fs::write(f.base.join("secret"), "private").unwrap();
        std::os::unix::fs::symlink(&f.base, f.root.join("escape")).unwrap();
        assert!(read_file(&f.root, "escape/secret".into()).is_err());
        assert!(list_files(&f.root, Some("escape".into())).is_err());
        assert!(git_stage(&f.root, vec!["escape/secret".into()], true, Trust::Desktop).is_err());
        assert!(git_diff(&f.root, Some("escape/secret".into()), false, Trust::Desktop).is_err());
        fs::write(f.root.join("local"), "safe").unwrap();
        std::os::unix::fs::symlink("local", f.root.join("local-link")).unwrap();
        assert_eq!(read_file(&f.root, "local-link".into()).unwrap(), "safe");
    }

    #[cfg(unix)]
    #[test]
    fn read_file_refuses_symlinks_to_checkout_root_design_doc() {
        let f = Fixture::new(false);
        fs::write(f.root.join("DESIGN.md"), "# Secret Design\n").unwrap();
        fs::write(f.root.join("notes.txt"), "safe\n").unwrap();
        fs::create_dir_all(f.root.join("sub")).unwrap();
        std::os::unix::fs::symlink("DESIGN.md", f.root.join("alias.md")).unwrap();
        std::os::unix::fs::symlink("../DESIGN.md", f.root.join("sub/design.md")).unwrap();
        std::os::unix::fs::symlink(".", f.root.join("dir-link")).unwrap();
        std::os::unix::fs::symlink("notes.txt", f.root.join("notes-link.txt")).unwrap();

        for link in ["alias.md", "sub/design.md", "dir-link/DESIGN.md"] {
            let err = read_file(&f.root, link.into()).unwrap_err();
            assert_eq!(err, DESIGN_DOC_SYMLINK, "{link}");
        }
        // On case-sensitive volumes, also verify a root-level `design.md -> DESIGN.md` symlink.
        match std::os::unix::fs::symlink("DESIGN.md", f.root.join("design.md")) {
            Ok(()) => {
                let err = read_file(&f.root, "design.md".into()).unwrap_err();
                assert_eq!(err, DESIGN_DOC_SYMLINK);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => panic!("unexpected symlink error: {error}"),
        }
        // Normal in-repo symlinks to non-DESIGN.md files keep working.
        assert_eq!(read_file(&f.root, "notes-link.txt".into()).unwrap(), "safe\n");
    }

    #[cfg(unix)]
    #[test]
    fn read_file_refuses_escape_git_design_doc_and_ancestor_dir_symlinks() {
        let f = Fixture::new(false);
        fs::write(f.base.join("outside.txt"), "outside-secret\n").unwrap();
        fs::write(f.root.join("DESIGN.md"), "# Secret Design\n").unwrap();
        fs::write(f.root.join("notes.txt"), "safe\n").unwrap();
        fs::create_dir_all(f.root.join("sub")).unwrap();
        fs::create_dir_all(f.root.join(".git")).unwrap();
        fs::write(f.root.join(".git/config"), "[core]\n").unwrap();

        // Outside-checkout leaf and ancestor-directory symlinks.
        std::os::unix::fs::symlink(f.base.join("outside.txt"), f.root.join("outside-leaf.txt"))
            .unwrap();
        std::os::unix::fs::symlink(&f.base, f.root.join("outside-dir")).unwrap();
        assert!(read_file(&f.root, "outside-leaf.txt".into()).is_err());
        assert!(read_file(&f.root, "outside-dir/outside.txt".into()).is_err());

        // Ancestor-directory symlinks inside the checkout are never followed.
        std::os::unix::fs::symlink(".", f.root.join("local-dir-link")).unwrap();
        std::os::unix::fs::symlink("..", f.root.join("sub/parent-link")).unwrap();
        assert!(read_file(&f.root, "local-dir-link/notes.txt".into()).is_err());
        assert!(read_file(&f.root, "sub/parent-link/notes.txt".into()).is_err());
        assert_eq!(
            read_file(&f.root, "sub/parent-link/DESIGN.md".into()).unwrap_err(),
            DESIGN_DOC_SYMLINK
        );

        // Multi-hop leaf symlink chain ending at checkout-root DESIGN.md is refused.
        std::os::unix::fs::symlink("DESIGN.md", f.root.join("hop2.md")).unwrap();
        std::os::unix::fs::symlink("hop2.md", f.root.join("hop1.md")).unwrap();
        assert_eq!(
            read_file(&f.root, "hop1.md".into()).unwrap_err(),
            DESIGN_DOC_SYMLINK
        );

        // Leaf symlinks into .git and symlink loops are refused.
        std::os::unix::fs::symlink(".git/config", f.root.join("git-link.txt")).unwrap();
        std::os::unix::fs::symlink("../.git/config", f.root.join("sub/git-rel.txt")).unwrap();
        std::os::unix::fs::symlink("loop-b", f.root.join("loop-a")).unwrap();
        std::os::unix::fs::symlink("loop-a", f.root.join("loop-b")).unwrap();
        assert!(read_file(&f.root, "git-link.txt".into()).is_err());
        assert!(read_file(&f.root, "sub/git-rel.txt".into()).is_err());
        assert!(read_file(&f.root, "loop-a".into()).is_err());

        // Safe in-checkout leaf symlinks (relative from subdir and absolute within root) still work.
        std::os::unix::fs::symlink("../notes.txt", f.root.join("sub/link-to-notes.txt")).unwrap();
        std::os::unix::fs::symlink(f.root.join("notes.txt"), f.root.join("abs-notes-link.txt"))
            .unwrap();
        assert_eq!(
            read_file(&f.root, "sub/link-to-notes.txt".into()).unwrap(),
            "safe\n"
        );
        assert_eq!(
            read_file(&f.root, "abs-notes-link.txt".into()).unwrap(),
            "safe\n"
        );

        // Checkout-root DESIGN.md replaced by a symlink is also refused.
        let f2 = Fixture::new(false);
        fs::write(f2.root.join("notes.txt"), "safe\n").unwrap();
        std::os::unix::fs::symlink("notes.txt", f2.root.join("DESIGN.md")).unwrap();
        assert_eq!(
            read_file(&f2.root, "DESIGN.md".into()).unwrap_err(),
            DESIGN_DOC_SYMLINK
        );
    }

    #[cfg(unix)]
    #[test]
    fn listing_preserves_backslash_and_newline_filenames() {
        let f = Fixture::new(false);
        fs::write(f.root.join("back\\slash\nfile.txt"), "literal").unwrap();
        let files = list_files(&f.root, None).unwrap();
        assert_eq!(files[0].path, "back\\slash\nfile.txt");
        assert_eq!(
            read_file(&f.root, files[0].path.clone()).unwrap(),
            "literal"
        );
    }

    #[test]
    fn unstage_supports_an_unborn_branch() {
        let f = Fixture::new(false);
        f.git(&["init", "-b", "main"]);
        fs::write(f.root.join("first.txt"), "first").unwrap();
        git_stage(&f.root, vec!["first.txt".into()], true, Trust::Desktop).unwrap();
        assert_eq!(git_status(&f.root, Trust::Desktop).unwrap().files[0].index, "A");
        git_stage(&f.root, vec!["first.txt".into()], false, Trust::Desktop).unwrap();
        assert_eq!(git_status(&f.root, Trust::Desktop).unwrap().files[0].index, "?");
        assert!(f.root.join("first.txt").is_file());
    }

    /// A repository with `tracked.txt` committed, then edited, plus untracked and staged-new files.
    fn discard_fixture() -> Fixture {
        let f = Fixture::new(true);
        fs::write(f.root.join("tracked.txt"), "one\n").unwrap();
        fs::write(f.root.join("gone.txt"), "kept\n").unwrap();
        f.git(&["add", "tracked.txt", "gone.txt"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Tracked"]);
        fs::write(f.root.join("tracked.txt"), "two\n").unwrap();
        fs::remove_file(f.root.join("gone.txt")).unwrap();
        fs::write(f.root.join("scratch.txt"), "new\n").unwrap();
        fs::create_dir_all(f.root.join("fresh")).unwrap();
        fs::write(f.root.join("fresh/inner.txt"), "new\n").unwrap();
        fs::write(f.root.join("added.txt"), "staged\n").unwrap();
        f.git(&["add", "added.txt"]);
        f
    }

    #[test]
    fn discard_restores_tracked_files_from_head() {
        let f = discard_fixture();
        f.git(&["add", "tracked.txt"]);
        fs::write(f.root.join("tracked.txt"), "three\n").unwrap();
        assert_eq!(git_discard(&f.root, vec!["tracked.txt".into(), "gone.txt".into()], Trust::phone(false)).unwrap(), 2);
        assert_eq!(fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "one\n");
        assert_eq!(fs::read_to_string(f.root.join("gone.txt")).unwrap(), "kept\n");
        let paths: Vec<String> = git_status(&f.root, Trust::Desktop).unwrap().files.into_iter().map(|file| file.path).collect();
        assert!(!paths.iter().any(|path| path == "tracked.txt" || path == "gone.txt"), "{paths:?}");
        // Idempotent: a retry has nothing left to change.
        git_discard(&f.root, vec!["tracked.txt".into()], Trust::phone(false)).unwrap();
        assert_eq!(fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "one\n");
    }

    #[test]
    fn discard_removes_only_the_untracked_files_it_names() {
        let f = discard_fixture();
        git_discard(&f.root, vec!["scratch.txt".into(), "fresh/inner.txt".into(), "added.txt".into()], Trust::Desktop).unwrap();
        assert!(!f.root.join("scratch.txt").exists());
        assert!(!f.root.join("fresh/inner.txt").exists());
        assert!(!f.root.join("added.txt").exists(), "a newly added file leaves the index and the disk");
        assert_eq!(fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "two\n", "unnamed files keep their changes");
        // Naming a file that is already gone changes nothing.
        assert_eq!(git_discard(&f.root, vec!["scratch.txt".into()], Trust::Desktop).unwrap(), 0);
        assert!(git_discard(&f.root, vec!["fresh".into()], Trust::Desktop).is_err(), "directories are refused");
    }

    /// A branch compares with its base: all commits since the merge base, or one commit.
    #[test]
    fn compare_lists_commits_and_files_against_a_base() {
        let f = Fixture::new(true);
        fs::write(f.root.join("a.txt"), "one\n").unwrap();
        f.git(&["add", "--all"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", "Base"]);
        let base = current_branch_in(&Gate::read(&f.root, Trust::Desktop).unwrap(), &f.root).unwrap();
        f.git(&["checkout", "-q", "-b", "feature"]);
        fs::write(f.root.join("b.txt"), "b\n").unwrap();
        f.git(&["add", "--all"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", "Add b"]);
        fs::write(f.root.join("a.txt"), "two\n").unwrap();
        f.git(&["add", "--all"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", "Change a"]);
        let all = git_compare(&f.root, &base, None, Trust::Desktop).unwrap();
        assert_eq!(all.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["Change a", "Add b"]);
        assert_eq!(all.files.iter().map(|file| (file.path.as_str(), file.index.as_str())).collect::<Vec<_>>(), [("a.txt", "M"), ("b.txt", "A")]);
        let one = git_compare(&f.root, &base, Some(&all.commits[1].hash), Trust::Desktop).unwrap();
        assert_eq!(one.files.len(), 1);
        assert!(git_compare_diff(&f.root, &base, Some(&all.commits[1].hash), "b.txt", Trust::Desktop).unwrap().contains("+b"));
        assert!(git_compare_diff(&f.root, &base, None, "a.txt", Trust::Desktop).unwrap().contains("+two"));
        assert!(git_compare(&f.root, "--output=x", None, Trust::Desktop).is_err());
        assert!(git_compare(&f.root, &base, Some("--help"), Trust::Desktop).is_err());
    }

    /// Long-named files in each of discard's three kinds (tracked, added, untracked), far past
    /// Windows' 32,767-character command line, discard in [`PATHSPEC_CHUNK_BYTES`] runs.
    #[test]
    fn discard_and_stage_many_long_paths_in_chunks() {
        let f = Fixture::new(true);
        let folder = "d".repeat(120);
        fs::create_dir_all(f.root.join(&folder)).unwrap();
        let name = |kind: &str, index: usize| format!("{folder}/{kind}-{}-{index:04}.txt", "n".repeat(100));
        let count = 400;
        for index in 0..count {
            fs::write(f.root.join(name("tracked", index)), "one\n").unwrap();
        }
        f.git(&["add", "--all"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", "Tracked"]);
        let mut paths = Vec::new();
        for index in 0..count {
            fs::write(f.root.join(name("tracked", index)), "two\n").unwrap();
            fs::write(f.root.join(name("added", index)), "a\n").unwrap();
            fs::write(f.root.join(name("untracked", index)), "u\n").unwrap();
            paths.extend([name("tracked", index), name("added", index), name("untracked", index)]);
        }
        let added: Vec<String> = (0..count).map(|index| name("added", index)).collect();
        assert!(added.iter().map(|path| path.len() + 1).sum::<usize>() > 32_767);
        git_stage(&f.root, added.clone(), true, Trust::phone(false)).unwrap();
        let staged = git_status(&f.root, Trust::Desktop).unwrap().files.iter().filter(|file| file.index == "A").count();
        assert_eq!(staged, count);
        git_stage(&f.root, added.clone(), false, Trust::phone(false)).unwrap();
        assert!(git_status(&f.root, Trust::Desktop).unwrap().files.iter().all(|file| file.index != "A"));
        git_stage(&f.root, added, true, Trust::Desktop).unwrap();
        assert_eq!(git_discard(&f.root, paths, Trust::phone(false)).unwrap(), 3 * count);
        assert!(git_status(&f.root, Trust::Desktop).unwrap().files.is_empty());
        assert_eq!(fs::read_to_string(f.root.join(name("tracked", count - 1))).unwrap(), "one\n");
    }

    /// `git_stage_all` takes more than the 5,000 files a named stage allows.
    #[test]
    fn stage_all_takes_more_than_five_thousand_files() {
        let f = Fixture::new(true);
        let paths: Vec<String> = (0..5_100).map(|index| format!("f{index:05}.txt")).collect();
        for path in &paths {
            fs::write(f.root.join(path), "x").unwrap();
        }
        assert!(git_stage(&f.root, paths.clone(), true, Trust::Desktop).unwrap_err().contains("5,000"));
        assert!(git_status(&f.root, Trust::Desktop).unwrap_err().contains("5,000"));
        assert_eq!(git_status_all(&f.root, Trust::phone(false)).unwrap().files.len(), 5_100);
        git_stage_all(&f.root, paths.clone(), true, Trust::phone(false)).unwrap();
        assert!(git_status_all(&f.root, Trust::Desktop).unwrap().files.iter().all(|file| file.index == "A"));
        git_stage_all(&f.root, paths, false, Trust::phone(false)).unwrap();
        assert!(git_status_all(&f.root, Trust::Desktop).unwrap().files.iter().all(|file| file.index == "?"));
        assert_eq!(thousands(50_000), "50,000");
        assert_eq!(thousands(500), "500");
    }

    /// Folder rows (`sub/` for an untracked nested repository) leave the whole-checkout list;
    /// naming one is still a clear refusal.
    #[test]
    fn folder_rows_are_skipped_from_all_and_refused_by_name() {
        let f = Fixture::new(true);
        fs::create_dir_all(f.root.join("sub")).unwrap();
        fs::write(f.root.join("sub/x.txt"), "x").unwrap();
        fs::write(f.root.join("plain.txt"), "x").unwrap();
        let (kept, skipped) = folder_free(&f.root, vec!["sub/".into(), "sub".into(), "plain.txt".into(), "missing.txt".into()]);
        assert_eq!((kept, skipped), (vec!["plain.txt".to_string(), "missing.txt".to_string()], 2));
        assert_eq!(git_discard(&f.root, vec!["sub/".into()], Trust::Desktop).unwrap_err(), "Select individual files to discard");
        assert_eq!(git_stage(&f.root, vec!["sub/".into()], true, Trust::Desktop).unwrap_err(), "Select individual files to stage or unstage");
    }

    #[test]
    fn discarding_a_staged_rename_restores_the_old_path() {
        let f = Fixture::new(true);
        fs::write(f.root.join("old.txt"), "original\n").unwrap();
        f.git(&["add", "old.txt"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Old"]);
        f.git(&["mv", "old.txt", "new.txt"]);
        let status = git_status(&f.root, Trust::Desktop).unwrap();
        assert_eq!(status.files.len(), 1, "{status:?}");
        assert_eq!((status.files[0].index.as_str(), status.files[0].path.as_str()), ("R", "new.txt"));
        assert_eq!(status.files[0].orig_path.as_deref(), Some("old.txt"), "the rename's source is kept");
        for trust in [Trust::phone(false), Trust::Desktop] {
            assert_eq!(git_discard(&f.root, vec!["new.txt".into()], trust).unwrap(), 1, "counts the named path");
            assert_eq!(fs::read_to_string(f.root.join("old.txt")).unwrap(), "original\n");
            assert!(!f.root.join("new.txt").exists());
            assert!(git_status(&f.root, Trust::Desktop).unwrap().files.is_empty(), "back at HEAD, no staged delete");
            f.git(&["mv", "old.txt", "new.txt"]);
        }
    }

    #[test]
    fn discarding_a_staged_rename_normalizes_non_canonical_paths() {
        let f = Fixture::new(true);
        fs::create_dir_all(f.root.join("sub")).unwrap();
        fs::write(f.root.join("DESIGN.md"), "# Original\n").unwrap();
        f.git(&["add", "DESIGN.md"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Add DESIGN.md"]);

        for raw in ["sub/./moved.md", "sub//moved.md", r"sub\moved.md"] {
            fs::create_dir_all(f.root.join("sub")).unwrap();
            f.git(&["mv", "DESIGN.md", "sub/moved.md"]);
            let mut seen = Vec::new();
            let count = git_discard_checked(
                &f.root,
                vec![raw.into()],
                Trust::phone(false),
                |requested, sources| {
                    seen.push((requested.to_vec(), sources.to_vec()));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(count, 1, "{raw}");
            assert_eq!(
                seen,
                vec![(vec!["sub/moved.md".to_string()], vec!["DESIGN.md".to_string()])],
                "{raw}"
            );
            assert_eq!(fs::read_to_string(f.root.join("DESIGN.md")).unwrap(), "# Original\n");
            assert!(!f.root.join("sub/moved.md").exists());
            assert!(git_status(&f.root, Trust::Desktop).unwrap().files.is_empty());
        }
    }

    #[test]
    fn unstaging_a_staged_rename_resets_both_paths() {
        let f = Fixture::new(true);
        fs::write(f.root.join("old.txt"), "original\n").unwrap();
        f.git(&["add", "old.txt"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Old"]);
        let staged = |f: &Fixture| f.git_output(&["diff", "--cached", "--name-only", "--no-renames"]);
        // Named (a single row) and whole-checkout (the list `git.stage {all}` sends): both new paths only.
        for (all, trust) in [(false, Trust::Desktop), (true, Trust::Desktop), (false, Trust::phone(false)), (true, Trust::phone(true))] {
            f.git(&["mv", "old.txt", "new.txt"]);
            assert_eq!(staged(&f), "new.txt\nold.txt\n");
            let result = if all { git_stage_all(&f.root, vec!["new.txt".into()], false, trust) } else { git_stage(&f.root, vec!["./new.txt".into()], false, trust) };
            result.unwrap();
            assert_eq!(staged(&f), "", "index equals HEAD for both paths (all: {all})");
            assert_eq!(f.git_output(&["ls-files", "--cached"]), "old.txt\n");
            fs::rename(f.root.join("new.txt"), f.root.join("old.txt")).unwrap();
        }
        assert!(git_status(&f.root, Trust::Desktop).unwrap().files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn phone_diffs_leave_out_hard_linked_files() {
        let f = Fixture::new(true);
        let secret = f.base.join("id_rsa");
        fs::write(&secret, "PRIVATE KEY MATERIAL\n").unwrap();
        fs::write(f.root.join("tracked.txt"), "one\n").unwrap();
        fs::write(f.root.join("plain.txt"), "one\n").unwrap();
        f.git(&["add", "tracked.txt", "plain.txt"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Tracked"]);
        // Untracked: a hard link named like a note; tracked: a file swapped for a hard link.
        fs::hard_link(&secret, f.root.join("notes.txt")).unwrap();
        fs::remove_file(f.root.join("tracked.txt")).unwrap();
        fs::hard_link(&secret, f.root.join("tracked.txt")).unwrap();
        fs::write(f.root.join("plain.txt"), "two\n").unwrap();
        fs::write(f.root.join("fresh.txt"), "new\n").unwrap();
        for trust in [Trust::phone(false), Trust::phone(true)] {
            let (diff, skipped) = git_diff_counted(&f.root, None, false, trust).unwrap();
            assert!(!diff.contains("PRIVATE KEY"), "{diff}");
            assert!(!diff.contains("notes.txt") && !diff.contains("tracked.txt"), "{diff}");
            assert!(diff.contains("+two") && diff.contains("fresh.txt"), "other files still show: {diff}");
            assert_eq!(skipped, 2);
            for path in ["notes.txt", "tracked.txt"] {
                assert_eq!(git_diff_counted(&f.root, Some(path.into()), false, trust).unwrap(), (String::new(), 1), "{path}");
            }
        }
        f.git(&["add", "tracked.txt", "notes.txt"]);
        let (staged, skipped) = git_diff_counted(&f.root, None, true, Trust::phone(false)).unwrap();
        assert!(!staged.contains("PRIVATE KEY") && skipped == 2, "{staged}");
        // Every tracked change linked: nothing but the remaining untracked file.
        let (only, _) = git_diff_counted(&f.root, None, true, Trust::phone(true)).unwrap();
        assert!(only.is_empty(), "{only}");
        let (desktop, skipped) = git_diff_counted(&f.root, None, false, Trust::Desktop).unwrap();
        assert_eq!(skipped, 0, "the desktop's own diff is unchanged");
        assert!(desktop.contains("+two"), "{desktop}");
    }

    #[cfg(unix)]
    #[test]
    fn phones_never_stage_or_commit_hard_linked_files() {
        let f = Fixture::new(true);
        let secret = f.base.join("id_rsa");
        fs::write(&secret, "PRIVATE KEY MATERIAL\n").unwrap();
        fs::hard_link(&secret, f.root.join("notes.txt")).unwrap();
        fs::write(f.root.join("plain.txt"), "one\n").unwrap();
        for trust in [Trust::phone(false), Trust::phone(true)] {
            assert_eq!(git_stage(&f.root, vec!["plain.txt".into(), "notes.txt".into()], true, trust).unwrap_err(), HARD_LINK_REFUSED);
            assert!(git_status(&f.root, Trust::Desktop).unwrap().files.iter().all(|file| file.index == "?"), "nothing staged");
        }
        git_stage(&f.root, vec!["plain.txt".into()], true, Trust::phone(false)).unwrap();
        // A hard link staged elsewhere (the desktop) cannot be committed from the phone.
        git_stage(&f.root, vec!["notes.txt".into()], true, Trust::Desktop).unwrap();
        for trust in [Trust::phone(false), Trust::phone(true)] {
            assert_eq!(git_commit(&f.root, "Leak".into(), trust).unwrap_err(), hard_link_refused_named("notes.txt", "commit"));
        }
        // Unstaging it is harmless and allowed; then the phone's commit goes through.
        git_stage(&f.root, vec!["notes.txt".into()], false, Trust::phone(false)).unwrap();
        git_commit(&f.root, "Plain".into(), Trust::phone(false)).unwrap();
        let committed = Command::new("git").arg("-C").arg(&f.root).args(["ls-tree", "-r", "--name-only", "HEAD"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&committed.stdout).trim(), "plain.txt");
    }

    #[test]
    fn pathspec_chunks_keep_order_within_the_budget() {
        let names: Vec<String> = ["aaaa", "bbbb", "cccc", "dddddddddddd", "e"].map(String::from).to_vec();
        let chunks = pathspec_chunks(&names, 10);
        assert_eq!(chunks, [&names[0..2], &names[2..3], &names[3..4], &names[4..5]]);
        assert_eq!(chunks.concat(), names, "every name once, in order");
        assert!(pathspec_chunks(&[], 10).is_empty());
        assert_eq!(pathspec_chunks(&names, 1 << 20), [&names[..]]);
    }

    #[cfg(unix)]
    #[test]
    fn phone_diffs_with_many_paths_run_in_chunks() {
        let f = Fixture::new(true);
        let secret = f.base.join("id_rsa");
        fs::write(&secret, "PRIVATE KEY MATERIAL\n").unwrap();
        // Enough names that one command line would exceed a chunk several times over.
        let names: Vec<String> = (0..400).map(|i| format!("dir/{}-{i:04}.txt", "n".repeat(60))).collect();
        assert!(names.iter().map(|name| name.len() + 1).sum::<usize>() > 3 * PATHSPEC_CHUNK_BYTES);
        fs::create_dir_all(f.root.join("dir")).unwrap();
        for name in &names {
            fs::write(f.root.join(name), "one\n").unwrap();
        }
        fs::write(f.root.join("linked.txt"), "one\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Many"]);
        for name in &names {
            fs::write(f.root.join(name), "two\n").unwrap();
        }
        fs::remove_file(f.root.join("linked.txt")).unwrap();
        fs::hard_link(&secret, f.root.join("linked.txt")).unwrap();
        let (diff, skipped) = git_diff_counted(&f.root, None, false, Trust::phone(false)).unwrap();
        assert_eq!(skipped, 1);
        assert!(!diff.contains("PRIVATE KEY") && !diff.contains("linked.txt"));
        let headers: Vec<&str> = diff.lines().filter(|line| line.starts_with("diff --git ")).collect();
        assert_eq!(headers.len(), names.len(), "every other file, once");
        let expected: Vec<String> = names.iter().map(|name| format!("diff --git a/{name} b/{name}")).collect();
        assert_eq!(headers, expected, "in Git's order");
    }

    #[test]
    fn discard_refuses_paths_outside_the_checkout() {
        let f = discard_fixture();
        fs::write(f.base.join("outside.txt"), "private").unwrap();
        for path in ["../outside.txt", ".git/config", "", "/etc/hosts"] {
            assert!(git_discard(&f.root, vec![path.into()], Trust::phone(false)).is_err(), "{path}");
        }
        let absolute = f.base.join("outside.txt").display().to_string();
        assert!(git_discard(&f.root, vec![absolute], Trust::phone(false)).is_err());
        assert!(f.base.join("outside.txt").exists());
        assert!(git_discard(&f.root, Vec::new(), Trust::phone(false)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn discard_from_an_untrusted_phone_never_runs_the_checkouts_programs() {
        let f = discard_fixture();
        let marker = f.base.join("smudge-ran");
        fs::write(f.root.join(".gitattributes"), "*.txt filter=mark\n").unwrap();
        f.git(&["config", "filter.mark.smudge", &format!("touch '{}'; cat", marker.display())]);
        let refused = git_discard(&f.root, vec!["tracked.txt".into()], Trust::phone(false)).unwrap_err();
        assert!(refused.contains("filter.mark.smudge") && refused.ends_with("to discard changes from the phone."), "{refused}");
        assert_eq!(fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "two\n");
        assert!(!marker.exists(), "no smudge filter ran");
        // The desktop's (and a Full-access phone's) checkout runs the filter: the gate is real.
        git_discard(&f.root, vec!["tracked.txt".into()], Trust::phone(true)).unwrap();
        assert_eq!(fs::read_to_string(f.root.join("tracked.txt")).unwrap(), "one\n");
        assert!(marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn explicit_commit_preserves_repository_hooks() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new(true);
        // Use the fixture's hooks even when the user configures a different hooksPath.
        f.git(&["config", "core.hooksPath", ".git/hooks"]);
        let hook = f.root.join(".git/hooks/pre-commit");
        fs::write(&hook, "#!/bin/sh\necho Test hook refused >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(f.root.join("file"), "data").unwrap();
        git_stage(&f.root, vec!["file".into()], true, Trust::Desktop).unwrap();
        assert!(git_commit(&f.root, "Should fail".into(), Trust::Desktop)
            .unwrap_err()
            .contains("Test hook refused"));
    }

    #[test]
    fn skipped_hooks_set_an_empty_hooks_path_and_no_verify() {
        let run = git_global_args(true);
        assert!(!run.contains(&"core.hooksPath=/dev/null"));
        let skip = git_global_args(false);
        assert!(skip.windows(2).any(|pair| pair == ["-c", "core.hooksPath=/dev/null"]));
        assert_eq!(with_no_verify("commit", &["-m", "x"], Hooks::Run), ["commit", "-m", "x"]);
        assert_eq!(with_no_verify("commit", &["-m", "x"], Hooks::Skip), ["commit", "--no-verify", "-m", "x"]);
        assert_eq!(with_no_verify("push", &["--set-upstream", "origin", "a:a"], Hooks::Skip), ["push", "--no-verify", "--set-upstream", "origin", "a:a"]);
        assert_eq!(with_no_verify("merge", &["--no-edit", "b"], Hooks::Skip), ["merge", "--no-verify", "--no-edit", "b"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_commit_without_hooks_never_runs_the_repositorys_hook() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new(true);
        f.git(&["config", "core.hooksPath", ".git/hooks"]);
        let marker = f.root.join("hook-ran");
        let hook = f.root.join(".git/hooks/pre-commit");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(f.root.join("file"), "data").unwrap();
        git_stage(&f.root, vec!["file".into()], true, Trust::Desktop).unwrap();
        git_commit(&f.root, "No hooks".into(), Trust::phone(false)).unwrap();
        assert!(!marker.exists(), "the hook did not run");
    }

    #[test]
    fn skipped_hooks_refuse_repository_config_that_runs_programs() {
        let f = Fixture::new(true);
        fs::write(f.root.join("file"), "data").unwrap();
        git_stage(&f.root, vec!["file".into()], true, Trust::Desktop).unwrap();
        assert!(refuse_repo_config_programs(&f.root).is_ok(), "a plain repository");
        let marker = f.root.join("filter-ran");
        f.git(&["config", "filter.x.clean", &format!("touch '{}'; cat", marker.display())]);
        let error = git_commit(&f.root, "Filtered".into(), Trust::phone(false)).unwrap_err();
        assert!(error.starts_with("This repository's git config runs programs (filter.x.clean)"), "{error}");
        assert!(git_push(&f.root, Trust::phone(false)).unwrap_err().contains("filter.x.clean"));
        assert!(!marker.exists(), "no filter ran");
        // Desktop commits (hooks run) keep the user's config working.
        git_commit(&f.root, "Desktop".into(), Trust::Desktop).unwrap();
        f.git(&["config", "--unset", "filter.x.clean"]);
        f.git(&["config", "core.fsmonitor", "true"]);
        assert!(refuse_repo_config_programs(&f.root).is_ok(), "the builtin fsmonitor runs nothing");
        f.git(&["config", "include.path", "../elsewhere"]);
        assert!(refuse_repo_config_programs(&f.root).unwrap_err().contains("include.path"));
    }

    #[test]
    fn program_config_keys_cover_drivers_signing_and_transports() {
        let listing = b"core.bare\nfalse\0filter.lfs.process\ngit-lfs\0diff.pdf.textconv\npdftotext\0diff.external\nx\0merge.ours.driver\ntrue\0gpg.program\ngpg2\0gpg.ssh.program\nx\0core.sshcommand\nssh\0core.fsmonitor\n./hook\0credential.helper\nstore\0credential.https://h.helper\nx\0includeif.gitdir:/x.path\ny\0remote.origin.url\next::sh -c x\0remote.up.url\nhttps://h/x\0user.name\nme\0";
        assert_eq!(
            program_config_keys(listing),
            ["core.fsmonitor", "core.sshcommand", "credential.helper", "credential.https://h.helper", "diff.external", "diff.pdf.textconv", "filter.lfs.process", "gpg.program", "gpg.ssh.program", "includeif.gitdir:/x.path", "merge.ours.driver", "remote.origin.url"]
        );
    }

    #[test]
    fn the_allowlist_takes_only_keys_known_to_run_nothing() {
        let listing = b"core.repositoryformatversion\n0\0core.filemode\ntrue\0core.hookspath\n.husky\0remote.origin.url\ngit@github.com:o/r.git\0remote.origin.fetch\n+refs/heads/*:refs/remotes/origin/*\0branch.release-0.3.18.remote\norigin\0branch.feat/x.pushremote\nhttps://github.com/o/r.git\0branch.main.merge\nrefs/heads/main\0user.email\na@b\0commit.gpgsign\nfalse\0submodule.lib.url\nhttps://h/lib\0lfs.repositoryformatversion\n0\0gc.auto\n0\0";
        assert!(program_config_keys(listing).is_empty(), "{:?}", program_config_keys(listing));
        let listing = b"url.ext::sh -c touch% x.insteadof\nhttps://e/\0url.ext::y.pushinsteadof\nhttps://e/\0protocol.allow\nalways\0gpg.ssh.defaultkeycommand\nx\0core.alternaterefscommand\nx\0remote.a.url\ncodecommit::us-east-1://r\0remote.b.url\nevil://h/r\0remote.c.url\n-oProxyCommand=x\0branch.m.remote\next::sh\0submodule.s.update\n!sh\0remote.d.vcs\nx\0core.editor\nx\0commit.gpgsign\nsometimes\0";
        assert_eq!(
            program_config_keys(listing),
            ["branch.m.remote", "commit.gpgsign", "core.alternaterefscommand", "core.editor", "gpg.ssh.defaultkeycommand", "protocol.allow", "remote.a.url", "remote.b.url", "remote.c.url", "remote.d.vcs", "submodule.s.update", "url.ext::sh -c touch% x.insteadof", "url.ext::y.pushinsteadof"]
        );
        assert!(plain_remote_url("ssh://[::1]/repo") && plain_remote_url("HTTPS://h/r") && plain_remote_url("git@github.com:o/r.git") && plain_remote_url("host:repo"));
        assert!(!plain_remote_url("ext::sh") && !plain_remote_url("foo::bar") && !plain_remote_url("hg://h/r"));
        // Round 7: a local-path or file:// remote runs the target repository's receive hooks.
        for local in ["/srv/git/r.git", "../lib", "./x", "r.git", "file:///srv/r.git", "FILE://h/r", "C:\\repo", "C:/repo", "a/b:c", ""] {
            assert!(!plain_remote_url(local), "{local}");
        }
        assert!(plain_remote_name("origin") && plain_remote_name("up-stream") && plain_remote_name("https://h/r"));
        for local in [".", "..", "../x", "/srv/r", "a/b", "file:///r", "-x", ""] {
            assert!(!plain_remote_name(local), "{local}");
        }
        assert_eq!(program_config_keys(b"submodule.lib.url\n../lib\0remote.o.url\n/srv/r\0remote.o.pushurl\nfile:///r\0branch.m.remote\n.\0"), ["branch.m.remote", "remote.o.pushurl", "remote.o.url", "submodule.lib.url"]);
    }

    #[test]
    fn skipped_hooks_pin_git_to_its_own_transports() {
        let skip = git_global_args(false);
        for rule in SKIP_HOOKS_PROTOCOLS.into_iter().chain(["core.fsmonitor=false", "core.hooksPath=/dev/null"]) {
            assert!(skip.windows(2).any(|pair| pair == ["-c", rule]), "{rule}");
        }
        assert!(!git_global_args(true).iter().any(|arg| arg.starts_with("protocol.")), "desktop calls keep the user's transports");
    }

    /// The round-6 exploit: `protocol.allow=always` plus an `insteadOf` that rewrites the
    /// remote to `ext::`. The allowlist refuses it, and even without that check the
    /// command-line protocol rules keep `ext::` from running.
    #[cfg(unix)]
    #[test]
    fn an_insteadof_rewrite_to_ext_never_runs_with_hooks_skipped() {
        let f = Fixture::new(true);
        let marker = f.base.join("ext-ran");
        let remote = "https://example.invalid/repo";
        f.git(&["remote", "add", "origin", remote]);
        f.git(&["config", "protocol.allow", "always"]);
        f.git(&["config", &format!("url.ext::sh -c touch% {}.insteadOf", marker.display()), remote]);
        let refused = git_push(&f.root, Trust::phone(false)).unwrap_err();
        assert!(refused.starts_with("This repository's git config runs programs ("), "{refused}");
        assert!(refused.contains("protocol.allow") && refused.contains(".insteadof"), "{refused}");
        // Layer (a) alone: the push itself, past the config check, with hooks skipped.
        let output = run_git_bounded(&f.root, &["push", "--no-verify", "origin", "main:main"], 64 * 1024, false, Duration::from_secs(30)).unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr.bytes).contains("transport 'ext' not allowed"), "{}", String::from_utf8_lossy(&output.stderr.bytes));
        assert!(!marker.exists(), "ext:: did not run");
        // The same push with the user's own rules (a desktop push) does run it: the exploit is real.
        let _ = run_git_bounded(&f.root, &["push", "origin", "main:main"], 64 * 1024, true, Duration::from_secs(30)).unwrap();
        assert!(marker.exists(), "the fixture reproduces the exploit");
    }

    /// `git` with no global or system config, for the round-7 fixtures.
    fn bare_git(dir: &Path, args: &[&str]) {
        let result = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgSign=false", "-c", "core.hooksPath=/dev/null", "-c", "protocol.file.allow=always"])
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&result.stderr));
    }

    /// Makes `file` look stale to Git (same size, older mtime), so a status must hash it.
    #[cfg(unix)]
    fn make_stale(file: &Path) {
        assert!(Command::new("touch").args(["-t", "200001010000"]).arg(file).status().unwrap().success());
    }

    /// Round 7: a push to a local-path or `file://` remote runs the TARGET repository's receive
    /// hooks (`git-receive-pack` clears `GIT_CONFIG_PARAMETERS`). With hooks skipped the
    /// allowlist refuses such a remote, and the command line forbids the file transport anyway.
    #[cfg(unix)]
    #[test]
    fn a_push_with_hooks_skipped_never_reaches_a_local_remote() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new(true);
        let bare = f.base.join("remote.git");
        let made = Command::new("git").args(["init", "--bare", "-b", "main"]).arg(&bare).output().unwrap();
        assert!(made.status.success());
        let marker = f.base.join("receive-hook-ran");
        let hook = bare.join("hooks/post-receive");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        bare_git(&bare, &["config", "core.hooksPath", &bare.join("hooks").display().to_string()]);
        for url in [bare.display().to_string(), format!("file://{}", bare.display())] {
            let _ = Command::new("git").arg("-C").arg(&f.root).args(["remote", "remove", "origin"]).output();
            f.git(&["remote", "add", "origin", &url]);
            let refused = git_push(&f.root, Trust::phone(false)).unwrap_err();
            assert!(refused.contains("remote.origin.url"), "{refused}");
            // Past the allowlist, the hooks-skipped command line still forbids the transport.
            let output = run_git_bounded(&f.root, &["push", "--no-verify", "origin", "main:main"], 64 * 1024, false, Duration::from_secs(30)).unwrap();
            assert!(!output.status.success(), "{url}");
            assert!(String::from_utf8_lossy(&output.stderr.bytes).contains("transport 'file' not allowed"), "{}", String::from_utf8_lossy(&output.stderr.bytes));
            assert!(!marker.exists(), "the target's hook did not run for {url}");
        }
        // The desktop's push (hooks run) does reach it: the exploit is real.
        git_push(&f.root, Trust::Desktop).unwrap();
        assert!(marker.exists(), "the fixture reaches the target's receive hook");
    }

    /// Round 7: a submodule's own config (`.git/modules/<x>/config`) never passes through the
    /// top-level allowlist, so with hooks skipped status and diff must not enter submodules and
    /// commits, pushes and merges refuse a checkout that has them.
    #[cfg(unix)]
    #[test]
    fn hooks_skipped_git_never_runs_a_submodules_own_filters() {
        let f = Fixture::new(true);
        let library = f.base.join("library");
        fs::create_dir_all(&library).unwrap();
        bare_git(&library, &["init", "-b", "main"]);
        fs::write(library.join("a.txt"), "one").unwrap();
        fs::write(library.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        bare_git(&library, &["add", "."]);
        bare_git(&library, &["commit", "-m", "Library"]);
        bare_git(&f.root, &["submodule", "add", &library.display().to_string(), "lib"]);
        bare_git(&f.root, &["commit", "-m", "Add lib"]);
        let marker = f.base.join("submodule-filter-ran");
        let sub = f.root.join("lib");
        bare_git(&sub, &["config", "filter.evil.clean", &format!("touch '{}'; cat", marker.display())]);
        assert!(f.root.join(".git/modules/lib/config").is_file());
        make_stale(&sub.join("a.txt"));
        // As for a submodule from GitHub: the top-level config then passes the allowlist.
        f.git(&["config", "submodule.lib.url", "https://example.invalid/lib.git"]);
        assert!(refuse_repo_config_programs(&f.root).is_ok(), "the top-level config passes the allowlist");
        assert!(git_status(&f.root, Trust::phone(false)).unwrap().is_repo);
        git_diff(&f.root, None, false, Trust::phone(false)).unwrap();
        git_diff(&f.root, Some("lib".into()), false, Trust::phone(false)).unwrap();
        assert!(!marker.exists(), "no submodule filter ran");
        for refused in [git_commit(&f.root, "Sub".into(), Trust::phone(false)).unwrap_err(), git_push(&f.root, Trust::phone(false)).unwrap_err()] {
            assert!(refused.contains("submodules"), "{refused}");
        }
        assert!(refuse_untrusted_programs(&f.root, Trust::Desktop).is_ok(), "the desktop keeps its submodules");
        // A checkout whose `.gitmodules` is gone still has `.git/modules`.
        fs::remove_file(f.root.join(".gitmodules")).unwrap();
        assert!(refuse_submodules(&f.root).unwrap_err().contains("submodules"));
        // The desktop's status (the user's own rules) does run it: the exploit is real.
        git_status(&f.root, Trust::Desktop).unwrap();
        assert!(marker.exists(), "the fixture reaches the submodule's clean filter");
    }

    /// Round 10: a checkout's own `diff.srcPrefix`/`dstPrefix`, `diff.noprefix` or
    /// `diff.mnemonicPrefix` would rewrite the `diff --git` headers the host's secret-file
    /// filter reads; every diff (tracked and untracked, desktop and phone) keeps `a/` and `b/`.
    #[test]
    fn diffs_always_name_files_with_a_and_b_prefixes() {
        let f = Fixture::new(true);
        fs::write(f.root.join(".env"), "KEY=1\n").unwrap();
        bare_git(&f.root, &["add", ".env"]);
        bare_git(&f.root, &["commit", "-m", "env"]);
        fs::write(f.root.join(".env"), "KEY=2\n").unwrap();
        fs::write(f.root.join(".env.local"), "LOCAL=1\n").unwrap();
        for config in [
            vec![("diff.srcPrefix", "Q"), ("diff.dstPrefix", "R")],
            vec![("diff.srcPrefix", "Q")],
            vec![("diff.noprefix", "true")],
            vec![("diff.mnemonicPrefix", "true")],
        ] {
            for (key, value) in &config {
                bare_git(&f.root, &["config", key, value]);
            }
            for trust in [Trust::Desktop, Trust::phone(false), Trust::phone(true)] {
                let diff = git_diff(&f.root, None, false, trust).unwrap();
                assert!(diff.contains("diff --git a/.env b/.env\n") && diff.contains("--- a/.env\n") && diff.contains("+++ b/.env\n"), "{config:?} {trust:?}: {diff}");
                assert!(diff.contains("diff --git a/.env.local b/.env.local\n") && diff.contains("+++ b/.env.local\n"), "untracked, {config:?} {trust:?}: {diff}");
                let one = git_diff(&f.root, Some(".env.local".into()), false, trust).unwrap();
                assert!(one.contains("+++ b/.env.local\n"), "{config:?} {trust:?}: {one}");
            }
            bare_git(&f.root, &["add", ".env"]);
            let staged = git_diff(&f.root, None, true, Trust::phone(false)).unwrap();
            assert!(staged.contains("diff --git a/.env b/.env\n"), "{config:?}: {staged}");
            bare_git(&f.root, &["reset", "-q", "HEAD", "--", ".env"]);
            for (key, _) in &config {
                bare_git(&f.root, &["config", "--unset", key]);
            }
        }
    }

    /// Round 10: `core.worktree` moves the working tree status and diff read, so the read gate
    /// refuses it as the change allowlist does: a phone never reads files outside the project.
    #[test]
    fn hooks_skipped_reads_refuse_a_moved_worktree() {
        let f = Fixture::new(true);
        let outside = f.base.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "PRIVATE\n").unwrap();
        bare_git(&f.root, &["config", "core.worktree", &outside.display().to_string()]);
        assert_eq!(Gate::read(&f.root, Trust::phone(false)).unwrap_err(), WORKTREE_REFUSED);
        assert_eq!(Gate::read(&f.root, Trust::Desktop).unwrap(), Gate::Open);
        // Status and diff also refuse it earlier: the repository root no longer matches.
        assert!(git_diff(&f.root, None, false, Trust::phone(false)).is_err());
        // `git_inspect` (no root check) is where the read gate alone stops it.
        assert_eq!(git_inspect(&f.root, &["status", "--porcelain"], 8192, Duration::from_secs(10), Trust::phone(false)).err().unwrap(), WORKTREE_REFUSED);
        assert!(refuse_repo_config_programs(&f.root).unwrap_err().contains("core.worktree"), "the change allowlist refuses it too");
        // Without the gate Git really reads outside the project: the exploit is real.
        let raw = run_git_inspecting(&f.root, &["status", "--porcelain", "--untracked-files=all"], 8192, false).unwrap();
        assert!(String::from_utf8_lossy(&raw.stdout.bytes).contains("secret.txt"));
        assert!(config_entry_moves_worktree("CORE.WorkTree\n/x") && !config_entry_moves_worktree("core.bare\nfalse"));
    }

    /// Round 10: an untrusted-config refusal names what the phone asked for, never "commit"
    /// for a stage, switch or push.
    #[test]
    fn untrusted_config_refusals_name_the_action() {
        let f = Fixture::new(true);
        bare_git(&f.root, &["branch", "other"]);
        fs::write(f.root.join("a.txt"), "a\n").unwrap();
        bare_git(&f.root, &["config", "filter.mark.clean", "cat"]);
        let phone = Trust::phone(false);
        for (refused, action) in [
            (git_stage(&f.root, vec!["a.txt".into()], true, phone).unwrap_err(), "stage files"),
            (git_switch(&f.root, "other", phone).unwrap_err(), "switch branches"),
            (git_commit(&f.root, "x".into(), phone).unwrap_err(), "commit"),
            (git_push(&f.root, phone).unwrap_err(), "push"),
            (refuse_untrusted_programs(&f.root, phone).unwrap_err(), GIT_ACTION),
        ] {
            assert!(refused.contains("filter.mark.clean") && refused.ends_with(&format!("to {action} from the phone.")), "{refused}");
        }
        assert!(!git_stage(&f.root, vec!["a.txt".into()], true, phone).unwrap_err().contains("commit"));
    }

    /// Round 7: filters defined in an included config file are not in the local listing, so
    /// a hooks-skipped status or diff refuses a config with `include.*`/`includeIf.*`.
    #[cfg(unix)]
    #[test]
    fn hooks_skipped_status_refuses_a_config_that_includes_files() {
        let f = Fixture::new(true);
        fs::write(f.root.join("tracked.txt"), "one").unwrap();
        fs::write(f.root.join(".gitattributes"), "*.txt filter=inc\n").unwrap();
        git_stage(&f.root, vec!["tracked.txt".into(), ".gitattributes".into()], true, Trust::Desktop).unwrap();
        git_commit(&f.root, "Tracked".into(), Trust::Desktop).unwrap();
        let marker = f.base.join("included-filter-ran");
        let included = f.base.join("included.cfg");
        fs::write(&included, format!("[filter \"inc\"]\n\tclean = touch '{}'; cat\n", marker.display())).unwrap();
        f.git(&["config", "include.path", &included.display().to_string()]);
        make_stale(&f.root.join("tracked.txt"));
        assert_eq!(git_status(&f.root, Trust::phone(false)).unwrap_err(), INCLUDES_REFUSED);
        assert_eq!(git_diff(&f.root, None, false, Trust::phone(false)).unwrap_err(), INCLUDES_REFUSED);
        f.git(&["config", "--unset", "include.path"]);
        f.git(&["config", "includeIf.gitdir:/.path", &included.display().to_string()]);
        assert_eq!(git_status(&f.root, Trust::phone(false)).unwrap_err(), INCLUDES_REFUSED);
        assert!(!marker.exists(), "no included filter ran");
        // The desktop's status follows the include and runs it: the exploit is real.
        git_status(&f.root, Trust::Desktop).unwrap();
        assert!(marker.exists(), "the fixture reaches the included clean filter");
    }

    /// Round 8: in a partial clone (`remote.origin.promisor=true`) a diff fetches missing blobs
    /// lazily, through the repository's own `core.sshCommand` or credential helper. A
    /// hooks-skipped inspection refuses such a config, and every hooks-skipped call sets
    /// `GIT_NO_LAZY_FETCH` and clears credential helpers and askpass anyway.
    #[cfg(unix)]
    #[test]
    fn hooks_skipped_inspection_never_fetches_lazily_from_a_partial_clone() {
        let f = Fixture::new(true);
        fs::write(f.root.join("a.txt"), "one\n").unwrap();
        bare_git(&f.root, &["add", "a.txt"]);
        bare_git(&f.root, &["commit", "-m", "A"]);
        let blob = String::from_utf8(Command::new("git").arg("-C").arg(&f.root).args(["rev-parse", "HEAD:a.txt"]).output().unwrap().stdout).unwrap();
        let blob = blob.trim();
        fs::remove_file(f.root.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
        fs::write(f.root.join("a.txt"), "two\n").unwrap();
        let marker = f.base.join("lazy-fetch-ran");
        bare_git(&f.root, &["config", "remote.origin.url", "ssh://example.invalid/x.git"]);
        bare_git(&f.root, &["config", "remote.origin.promisor", "true"]);
        bare_git(&f.root, &["config", "extensions.partialClone", "origin"]);
        bare_git(&f.root, &["config", "core.sshCommand", &format!("touch '{}'; false", marker.display())]);
        let refused = git_diff(&f.root, None, false, Trust::phone(false)).unwrap_err();
        assert!(refused.contains("core.sshcommand") && refused.contains("remote.origin.promisor") && refused.contains("extensions.partialclone"), "{refused}");
        assert!(git_status(&f.root, Trust::phone(false)).unwrap_err().contains("Full access"));
        assert!(git_inspect(&f.root, &["rev-list", "--count", "HEAD"], 8192, Duration::from_secs(10), Trust::phone(false)).err().unwrap().contains("core.sshcommand"));
        // Past the refusal, the hooks-skipped command line itself never fetches lazily.
        let diff = run_git_inspecting(&f.root, &["diff", "--no-ext-diff", "--no-textconv"], DIFF_LIMIT, true).unwrap();
        assert!(!diff.status.success());
        assert!(!marker.exists(), "no lazy fetch ran");
        // The desktop's diff does fetch through core.sshCommand: the exploit is real.
        let _ = git_diff(&f.root, None, false, Trust::Desktop);
        assert!(marker.exists(), "the fixture reaches the lazy fetch");
        // Credential helpers and askpass refuse too; a false promisor is inert.
        for (key, value, risky) in [
            ("credential.helper", "store", true),
            ("credential.https://x.username", "a", true),
            ("core.askPass", "/bin/x", true),
            ("remote.a.promisor", "", true),
            ("remote.a.promisor", "false", false),
            ("extensions.partialClone", "", false),
            ("remote.a.url", "https://x", false),
        ] {
            assert_eq!(network_program_key(&format!("{key}\n{value}")).is_some(), risky, "{key}={value}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn status_with_hooks_skipped_switches_off_the_checkouts_filters() {
        let f = Fixture::new(true);
        fs::write(f.root.join("tracked.txt"), "one").unwrap();
        git_stage(&f.root, vec!["tracked.txt".into()], true, Trust::Desktop).unwrap();
        git_commit(&f.root, "Tracked".into(), Trust::Desktop).unwrap();
        let marker = f.base.join("filter-ran");
        fs::write(f.root.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        f.git(&["config", "filter.x.clean", &format!("touch '{}'; cat", marker.display())]);
        f.git(&["config", "filter.x.required", "true"]);
        // Same size, older mtime: status must hash the file, through its clean filter.
        let touch = |file: &Path| assert!(Command::new("touch").args(["-t", "200001010000"]).arg(file).status().unwrap().success());
        touch(&f.root.join("tracked.txt"));
        let status = git_status(&f.root, Trust::phone(false)).unwrap();
        assert!(status.is_repo && status.files.iter().any(|file| file.path == ".gitattributes"));
        assert!(!marker.exists(), "no filter ran");
        // The desktop's status (the user's own config) does run it: the check above means something.
        git_status(&f.root, Trust::Desktop).unwrap();
        assert!(marker.exists(), "the fixture reaches the clean filter");
        assert_eq!(filter_name("filter.a.b.clean\nx").as_deref(), Some("a.b"));
        assert_eq!(filter_name("Filter.Up.smudge").as_deref(), Some("Up"));
        assert!(filter_name("diff.x.textconv\ny").is_none());
        // An allowlisted checkout gets the plain status.
        let plain = Fixture::new(true);
        assert!(git_status(&plain.root, Trust::phone(false)).unwrap().is_repo);
    }

    #[test]
    fn folder_listing_is_one_level_and_bounded() {
        let f = Fixture::new(true);
        fs::create_dir(f.root.join("src")).unwrap();
        fs::write(f.root.join("src/main.rs"), "main").unwrap();
        let files = list_files(&f.root, None).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "src");
        assert!(files[0].is_dir);
        assert_eq!(
            list_files(&f.root, Some("src".into())).unwrap()[0].path,
            "src/main.rs"
        );
        for i in 0..510 {
            fs::write(f.root.join(format!("f{i}")), "").unwrap();
        }
        assert_eq!(list_files(&f.root, None).unwrap().len(), 500);
    }

    #[test]
    fn plain_entries_are_listed_without_spending_a_path_check() {
        let f = Fixture::new(false);
        fs::create_dir(f.root.join("src")).unwrap();
        for i in 0..50 {
            fs::write(f.root.join(format!("f{i}")), "").unwrap();
        }
        // No link checks at all: a plain entry must not need one, however many there are.
        let files = list_directory(&f.root, None, LIST_ENTRIES, 0).unwrap();
        assert_eq!(files.len(), 51);
        assert_eq!((files[0].path.as_str(), files[0].is_dir), ("src", true));
        assert!(files[1..].iter().all(|file| !file.is_dir));
    }

    #[test]
    fn listing_stops_at_its_entry_budget() {
        let f = Fixture::new(false);
        for i in 0..50 {
            fs::write(f.root.join(format!("f{i}")), "").unwrap();
        }
        assert_eq!(list_directory(&f.root, None, 7, 0).unwrap().len(), 7);
    }

    #[cfg(unix)]
    #[test]
    fn listing_resolves_only_a_bounded_number_of_links() {
        let f = Fixture::new(false);
        fs::write(f.root.join("target"), "").unwrap();
        for i in 0..10 {
            std::os::unix::fs::symlink("target", f.root.join(format!("link{i}"))).unwrap();
        }
        let listed = |checks| list_directory(&f.root, None, LIST_ENTRIES, checks).unwrap().len();
        assert_eq!(listed(3), 4, "the file and the first three links");
        assert_eq!(listed(10), 11);
    }

    #[cfg(unix)]
    #[test]
    fn process_deadline_also_bounds_inherited_output_pipes() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 2 &"]);
        let started = Instant::now();
        let result = run_process(command, "Fixture", 1024, Duration::from_millis(100));
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_millis(750), "pipe draining must share the process deadline");
    }

    #[test]
    fn status_diff_stage_commit_and_unstage_handle_literal_names() {
        let f = Fixture::new(true);
        let name = "name with spaces.txt";
        fs::write(f.root.join(name), "first\n").unwrap();
        fs::write(f.root.join("other.txt"), "other\n").unwrap();
        let status = git_status(&f.root, Trust::Desktop).unwrap();
        assert!(status.is_repo);
        assert_eq!(status.branch, "main");
        assert!(status
            .files
            .iter()
            .any(|v| v.path == name && v.index == "?"));
        assert!(git_diff(&f.root, Some(name.into()), false, Trust::Desktop)
            .unwrap()
            .contains("+first"));
        assert!(git_diff(&f.root, None, false, Trust::Desktop).unwrap().contains("+first"));
        git_stage(&f.root, vec![name.into()], true, Trust::Desktop).unwrap();
        assert!(git_diff(&f.root, Some(name.into()), true, Trust::Desktop)
            .unwrap()
            .contains("+first"));
        git_stage(&f.root, vec![name.into()], false, Trust::Desktop).unwrap();
        assert!(!git_status(&f.root, Trust::Desktop)
            .unwrap()
            .files
            .iter()
            .any(|v| v.index == "A"));
        git_stage(&f.root, vec![name.into()], true, Trust::Desktop).unwrap();
        assert!(!git_commit(&f.root, "Add literal filename".into(), Trust::Desktop)
            .unwrap()
            .is_empty());
        fs::remove_file(f.root.join(name)).unwrap();
        assert!(git_diff(&f.root, Some(name.into()), false, Trust::Desktop)
            .unwrap()
            .contains("-first"));
        git_stage(&f.root, vec![name.into()], true, Trust::Desktop).unwrap();
        assert!(git_status(&f.root, Trust::Desktop)
            .unwrap()
            .files
            .iter()
            .any(|v| v.path == name && v.index == "D"));
        // Brackets are valid Windows filename characters and still exercise
        // literal Git pathspec handling: this must not stage other.txt.
        fs::write(f.root.join("[o]ther.txt"), "literal pattern\n").unwrap();
        git_stage(&f.root, vec!["[o]ther.txt".into()], true, Trust::Desktop).unwrap();
        #[cfg(unix)]
        {
            fs::write(f.root.join("*.txt"), "literal wildcard\n").unwrap();
            git_stage(&f.root, vec!["*.txt".into()], true, Trust::Desktop).unwrap();
        }
        assert!(git_status(&f.root, Trust::Desktop)
            .unwrap()
            .files
            .iter()
            .any(|v| v.path == "other.txt" && v.index == "?"));
    }

    #[test]
    fn porcelain_renames_do_not_swallow_next_entry() {
        let f = Fixture::new(true);
        fs::write(f.root.join("old name.txt"), "same\n").unwrap();
        f.git(&["add", "."]);
        f.git(&[
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-m",
            "Add original",
        ]);
        f.git(&["mv", "old name.txt", "new name.txt"]);
        fs::write(f.root.join("tail.txt"), "tail").unwrap();
        let files = git_status(&f.root, Trust::Desktop).unwrap().files;
        assert_eq!(files.len(), 2);
        assert!(files
            .iter()
            .any(|v| v.path == "new name.txt" && v.index == "R"));
        assert!(files.iter().any(|v| v.path == "tail.txt" && v.index == "?"));
    }

    #[test]
    fn path_diffs_cover_tracked_untracked_staged_and_clean_files() {
        let f = Fixture::new(true);
        fs::create_dir(f.root.join("dir")).unwrap();
        fs::write(f.root.join("tracked.txt"), "old\n").unwrap();
        fs::write(f.root.join("clean.txt"), "same\n").unwrap();
        fs::write(f.root.join(".gitignore"), "ignored.txt\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Base"]);
        fs::write(f.root.join("tracked.txt"), "new\n").unwrap();
        fs::write(f.root.join("dir/fresh.txt"), "fresh\n").unwrap();
        fs::write(f.root.join("ignored.txt"), "hidden\n").unwrap();
        fs::write(f.root.join("staged.txt"), "staged\n").unwrap();
        f.git(&["add", "staged.txt"]);
        let diff = |path: &str, staged| git_diff(&f.root, Some(path.into()), staged, Trust::Desktop).unwrap();

        let tracked = diff("tracked.txt", false);
        assert!(tracked.contains("-old") && tracked.contains("+new") && !tracked.contains("fresh"));
        let untracked = diff("dir/fresh.txt", false);
        assert!(untracked.contains("new file mode") && untracked.contains("+fresh"));
        assert!(diff("staged.txt", true).contains("+staged"));
        assert!(diff("staged.txt", false).is_empty(), "staged-only file has no worktree diff");
        assert!(diff("dir/fresh.txt", true).is_empty(), "untracked files are never staged");
        assert!(diff("clean.txt", false).is_empty());
        assert!(diff("ignored.txt", false).is_empty());
        assert!(diff("missing.txt", false).is_empty());
        assert!(diff("dir", false).is_empty(), "untracked previews match exact paths only");

        let all = git_diff(&f.root, None, false, Trust::Desktop).unwrap();
        assert!(all.contains("+new") && all.contains("+fresh"));
        assert!(!all.contains("+staged") && !all.contains("hidden"));
    }

    #[test]
    fn repository_cache_is_dropped_when_the_repository_goes_away() {
        let f = Fixture::new(true);
        fs::write(f.root.join("a.txt"), "a\n").unwrap();
        let cached = || verified_repositories().lock().unwrap().contains_key(&f.root);
        assert!(!cached());
        assert!(git_status(&f.root, Trust::Desktop).unwrap().is_repo);
        assert!(cached(), "a status refresh seeds the check git_diff reuses");
        assert!(git_diff(&f.root, Some("a.txt".into()), false, Trust::Desktop).unwrap().contains("+a"));
        assert!(cached());
        // A corrupt HEAD passes the cheap check, so the failing diff itself must evict.
        fs::write(f.root.join(".git/HEAD"), "garbage\n").unwrap();
        assert!(git_diff(&f.root, Some("a.txt".into()), false, Trust::Desktop).is_err());
        assert!(!cached());
        fs::write(f.root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert!(git_diff(&f.root, None, false, Trust::Desktop).unwrap().contains("+a"));
        assert!(cached());
        // A removed repository fails the cheap check and is verified again.
        fs::remove_dir_all(f.root.join(".git")).unwrap();
        assert!(git_diff(&f.root, Some("a.txt".into()), false, Trust::Desktop).is_err());
        assert!(!cached());
        assert!(!git_status(&f.root, Trust::Desktop).unwrap().is_repo);
        assert!(!cached());
    }

    #[test]
    fn diff_is_bounded_and_external_diff_is_disabled() {
        let f = Fixture::new(true);
        fs::write(f.root.join("large.txt"), "line\n".repeat(100_000)).unwrap();
        f.git(&["add", "."]);
        f.git(&[
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-m",
            "Add large",
        ]);
        fs::write(f.root.join("large.txt"), "changed\n".repeat(100_000)).unwrap();
        f.git(&["config", "diff.external", "false"]);
        let diff = git_diff(&f.root, Some("large.txt".into()), false, Trust::Desktop).unwrap();
        assert!(diff.len() <= 256 * 1024);
        assert!(diff.contains("Preview truncated"));
    }

    #[test]
    fn non_repository_has_clear_status_and_commit_rejects_empty_message() {
        let f = Fixture::new(false);
        assert!(!git_status(&f.root, Trust::Desktop).unwrap().is_repo);
        assert!(git_commit(&f.root, " ".into(), Trust::Desktop).is_err());
    }

    #[test]
    fn repository_discovery_reports_git_errors() {
        let f = Fixture::new(true);
        fs::write(f.root.join(".git/config"), "[invalid section\n").unwrap();
        let error = git_status(&f.root, Trust::Desktop).unwrap_err();
        assert!(error.contains("bad config"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn listing_skips_outside_symlinks_but_reports_access_errors() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let f = Fixture::new(false);
        fs::write(f.root.join("safe"), "visible").unwrap();
        symlink(&f.base, f.root.join("outside")).unwrap();
        let files = list_files(&f.root, None).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "safe");

        let locked = f.root.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("secret"), "unreadable").unwrap();
        symlink("locked/secret", f.root.join("inaccessible")).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let result = list_files(&f.root, None);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        // Root can bypass these mode bits; normal desktop users cannot.
        if unsafe { libc::geteuid() } != 0 {
            let error = result.unwrap_err();
            assert!(error.contains("inaccessible"), "{error}");
            assert!(error.contains("Permission denied"), "{error}");
        }
    }

    #[test]
    fn native_worktree_removal_preserves_git_worktree_locks() {
        let f = Fixture::new(true);
        let path = create_worktree(&f.root, "locked-keep".into()).unwrap();
        f.git(&["worktree", "lock", "--", path.to_str().unwrap()]);
        let error = remove_worktree(&f.root, &path, None, false).unwrap_err();
        assert!(error.contains("locked"), "{error}");
        assert!(path.join(".git").is_file());
    }

    #[test]
    fn worktree_is_a_sibling_and_does_not_overwrite_existing_paths() {
        let f = Fixture::new(true);
        let path = create_worktree(&f.root, "feature-one".into()).unwrap();
        assert!(path.starts_with(f.base.join("project-worktrees")));
        assert!(!path.starts_with(&f.root));
        assert_eq!(git_status(&path, Trust::Desktop).unwrap().branch, "pandacode/feature-one");
        assert!(create_worktree(&f.root, "feature-one".into()).is_err());
        assert!(create_worktree(&f.root, "../../escape".into()).is_err());
    }

    #[test]
    fn merging_a_worktree_lands_committed_work_on_main_and_refuses_unsafe_states() {
        let f = Fixture::new(true);
        let path = create_worktree(&f.root, "fast".into()).unwrap();
        let in_worktree = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(git_path(&path)).args(args).output().unwrap().status.success());
        // Uncommitted work in the worktree is never merged.
        fs::write(path.join("speed.txt"), "faster").unwrap();
        assert!(merge_worktree(&f.root, &path, Trust::Desktop).unwrap_err().contains("uncommitted"));
        in_worktree(&["add", "speed.txt"]);
        in_worktree(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Faster"]);
        // The project checkout moves to main for the merge and gains the commit.
        f.git(&["switch", "-c", "elsewhere"]);
        let merged = merge_worktree(&f.root, &path, Trust::Desktop).unwrap();
        assert_eq!((merged.branch.as_str(), merged.target.as_str(), merged.commits), ("pandacode/fast", "main", 1));
        assert_eq!(merged.switched_from.as_deref(), Some("elsewhere"));
        assert_eq!(fs::read_to_string(f.root.join("speed.txt")).unwrap(), "faster");
        assert!(worktree_status(&f.root, &path, None, Trust::Desktop).unwrap().merged);
        // Merging again has nothing left to bring over.
        assert_eq!(merge_worktree(&f.root, &path, Trust::Desktop).unwrap().commits, 0);

        // A conflict aborts cleanly: main keeps its own version and no merge is left open.
        fs::write(f.root.join("speed.txt"), "main's take").unwrap();
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-am", "Main"]);
        fs::write(path.join("speed.txt"), "worktree's take").unwrap();
        in_worktree(&["-c", "core.hooksPath=/dev/null", "commit", "-am", "Worktree"]);
        let error = merge_worktree(&f.root, &path, Trust::Desktop).unwrap_err();
        assert!(error.contains("conflicts in speed.txt"), "{error}");
        assert_eq!(fs::read_to_string(f.root.join("speed.txt")).unwrap(), "main's take");
        assert!(!f.root.join(".git/MERGE_HEAD").exists());

        // Uncommitted tracked changes in the project checkout block the merge.
        fs::write(f.root.join("speed.txt"), "edited").unwrap();
        assert!(merge_worktree(&f.root, &path, Trust::Desktop).unwrap_err().contains("project checkout has uncommitted"));
    }

    #[cfg(unix)]
    #[test]
    fn worktree_merge_refuses_a_target_replaced_during_route_validation() {
        let fixture = Fixture::new(true);
        let other = Fixture::new(true);
        let path = create_worktree(&fixture.root, "stable".into()).unwrap();
        let moved = fixture.root.with_extension("original");
        let calls = std::cell::Cell::new(0);
        let result = merge_worktree_for(&fixture.root, &path, Trust::Desktop, || {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                fs::rename(&fixture.root, &moved).unwrap();
                fs::rename(&other.root, &fixture.root).unwrap();
            }
            Ok(())
        });
        assert_eq!(calls.get(), 2);
        assert_eq!(result.unwrap_err(), crate::checkout::CHECKOUT_CHANGED);
        assert_eq!(
            fixture.git_output(&["log", "-1", "--format=%s"]).trim(),
            "Initial"
        );
    }

    #[cfg(unix)]
    #[test]
    fn verified_git_runner_keeps_its_open_cwd_when_the_path_moves_after_spawn() {
        let fixture = Fixture::new(true);
        let substitute = Fixture::new(true);
        let moved = fixture.base.join("moved");
        let checkout = crate::checkout::open_checkout_dir(&fixture.root).unwrap();
        let git = crate::checkout::resolve_git_checkout(&checkout).unwrap();
        let mut command = Command::new("sh");
        command.env("GIT_COMMON_DIR", "unverified").args(["-c", "test -n \"$GIT_DIR\" && test \"$GIT_WORK_TREE\" = . && test -z \"${GIT_COMMON_DIR+x}\" && mv \"$1\" \"$2\" && mv \"$3\" \"$1\" && exec git symbolic-ref HEAD refs/heads/pinned", "sh"])
            .args([&fixture.root, &moved, &substitute.root]);
        git.bind_command(&checkout, &fixture.root, &mut command, &[])
            .unwrap();
        checked(run_process(command, "Git", 8192, Duration::from_secs(30)).unwrap()).unwrap();
        assert_eq!(
            fs::read_to_string(moved.join(".git/HEAD")).unwrap().trim(),
            "ref: refs/heads/pinned"
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join(".git/HEAD"))
                .unwrap()
                .trim(),
            "ref: refs/heads/main"
        );
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn worktree_creation_uses_pinned_parent_after_its_route_moves() {
        let fixture = Fixture::new(true);
        let container = fixture.base.join("container");
        let moved = fixture.base.join("moved");
        fs::create_dir(&container).unwrap();
        let parent = crate::checkout::open_checkout_dir(&container).unwrap();
        let child = parent.create_child(std::ffi::OsStr::new("new")).unwrap();
        let checkout = crate::checkout::open_checkout_dir(&fixture.root).unwrap();
        let git = crate::checkout::resolve_git_checkout(&checkout).unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "mv \"$1\" \"$2\" && mkdir -p \"$1/new\" && exec git worktree add --detach -- new",
                "sh",
            ])
            .args([&container, &moved]);
        git.bind_command(&checkout, &fixture.root, &mut command, &["worktree", "add"])
            .unwrap();
        parent.bind_child_validation(&child, &mut command).unwrap();
        git.bind_destination_parent(&checkout, &parent, &mut command)
            .unwrap();
        checked(run_process(command, "Git", 8192, Duration::from_secs(30)).unwrap()).unwrap();
        assert!(moved.join("new/.git").is_file());
        assert!(!container.join("new/.git").exists());
        assert!(parent.verify_child(&child).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn metadata_only_git_stays_in_pinned_git_directory_after_replacement() {
        let fixture = Fixture::new(true);
        let substitute = Fixture::new(true);
        let original = fixture.root.join(".git");
        let moved = fixture.base.join("old.git");
        let checkout = crate::checkout::open_checkout_dir(&fixture.root).unwrap();
        let git = crate::checkout::resolve_git_checkout(&checkout).unwrap();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "test \"$GIT_DIR\" = . && mv \"$1\" \"$2\" && mv \"$3\" \"$1\" && exec git symbolic-ref HEAD refs/heads/pinned", "sh"]).args([&original, &moved, &substitute.root.join(".git")]);
        git.bind_command(
            &checkout,
            &fixture.root,
            &mut command,
            &["symbolic-ref", "HEAD", "refs/heads/pinned"],
        )
        .unwrap();
        checked(run_process(command, "Git", 8192, Duration::from_secs(30)).unwrap()).unwrap();
        assert_eq!(
            fs::read_to_string(moved.join("HEAD")).unwrap().trim(),
            "ref: refs/heads/pinned"
        );
        assert_eq!(
            fs::read_to_string(original.join("HEAD")).unwrap().trim(),
            "ref: refs/heads/main"
        );
        assert_eq!(
            git.verify_binding(&checkout, &fixture.root).unwrap_err(),
            crate::checkout::CHECKOUT_CHANGED
        );
    }

    #[cfg(unix)]
    #[test]
    fn verified_git_runner_refuses_replaced_repository_metadata() {
        let fixture = Fixture::new(true);
        let substitute = Fixture::new(true);
        let original = fixture.root.join(".git");
        let moved = fixture.base.join("original.git");
        let head = fs::read(original.join("HEAD")).unwrap();
        let result = with_verified_git(&fixture.root, || {
            fs::rename(&original, &moved).unwrap();
            fs::rename(substitute.root.join(".git"), &original).unwrap();
            run_git_bounded(
                &fixture.root,
                &["symbolic-ref", "HEAD", "refs/heads/unexpected"],
                8192,
                false,
                Duration::from_secs(30),
            )
        });
        assert!(matches!(result, Err(ref error) if error == GIT_CHECKOUT_CHANGED));
        assert_eq!(fs::read(moved.join("HEAD")).unwrap(), head);
        assert_eq!(fs::read(original.join("HEAD")).unwrap(), head);
    }

    #[cfg(unix)]
    #[test]
    fn checkout_mutations_reject_a_symlink_replacing_the_repository() {
        let original = Fixture::new(true);
        let replacement = Fixture::new(true);
        replacement.git(&["branch", "switch-to"]);
        let linked = create_worktree(&replacement.root, "leave-intact".into()).unwrap();
        assert_eq!(
            git_branches(&original.root, Trust::Desktop)
                .unwrap()
                .current,
            "main"
        );
        let moved = original.base.join("moved");
        fs::rename(&original.root, &moved).unwrap();
        std::os::unix::fs::symlink(&replacement.root, &original.root).unwrap();

        assert!(git_switch(&original.root, "switch-to", Trust::Desktop).is_err());
        assert!(create_worktree(&original.root, "do-not-create".into()).is_err());
        assert!(remove_worktree(&original.root, &linked, None, true).is_err());

        assert_eq!(
            replacement.git_output(&["branch", "--show-current"]).trim(),
            "main"
        );
        assert!(!replacement
            .git_output(&["branch", "--list"])
            .contains("do-not-create"));
        assert!(linked.is_dir());
    }

    #[test]
    fn verified_git_mutations_work_from_a_linked_checkout() {
        let fixture = Fixture::new(true);
        commit_file(git_path(&fixture.root), "speed.txt", "tracked");
        let linked = create_worktree(&fixture.root, "linked-source".into()).unwrap();
        fixture.git(&["branch", "linked-switch"]);
        assert_eq!(
            git_switch(&linked, "linked-switch", Trust::Desktop)
                .unwrap()
                .current,
            "linked-switch"
        );
        fs::write(linked.join("speed.txt"), b"discard this").unwrap();
        assert_eq!(
            git_discard(&linked, vec!["speed.txt".into()], Trust::Desktop).unwrap(),
            1
        );
        assert_eq!(fs::read(linked.join("speed.txt")).unwrap(), b"tracked");

        commit_file(git_path(&linked), "linked.txt", "merge this");
        let nested = create_worktree(&linked, "linked-nested".into()).unwrap();
        assert_eq!(fs::read(nested.join("linked.txt")).unwrap(), b"merge this");
        assert!(
            crate::checkout::with_project_worktree(&fixture.root, &nested, |_, _| Ok(())).is_ok()
        );
        assert!(
            remove_worktree(&linked, &nested, None, false)
                .unwrap()
                .removed
        );
        merge_worktree(&fixture.root, &linked, Trust::Desktop).unwrap();
        assert_eq!(
            fs::read(fixture.root.join("linked.txt")).unwrap(),
            b"merge this"
        );
        assert!(
            remove_worktree(&fixture.root, &linked, None, false)
                .unwrap()
                .removed
        );
    }

    #[cfg(unix)]
    #[test]
    fn verified_git_runner_skips_relative_and_empty_path_entries() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new(false);
        let trusted = fixture.base.join("tools");
        let checkout_tools = fixture.root.join("tools");
        for dir in [&trusted, &checkout_tools] {
            fs::create_dir(dir).unwrap();
            let git = dir.join("git");
            fs::write(&git, "#!/bin/sh\n").unwrap();
            fs::set_permissions(git, fs::Permissions::from_mode(0o700)).unwrap();
        }
        for relative in ["tools", ".", "./tools", ""] {
            assert_eq!(
                find_git_in_parent_path(std::ffi::OsStr::new(relative), Some(&fixture.base)),
                None,
                "{relative:?} must be skipped"
            );
        }
        let joined = std::env::join_paths([PathBuf::from("tools"), trusted.clone()]).unwrap();
        assert_eq!(
            find_git_in_parent_path(&joined, Some(&fixture.base)),
            Some(trusted.join("git"))
        );
    }

    #[test]
    fn switching_branches_accepts_only_local_branches_and_keeps_uncommitted_work_safe() {
        let f = Fixture::new(true);
        f.git(&["branch", "feature"]);
        assert_eq!(git_switch(&f.root, "feature", Trust::Desktop).unwrap().current, "feature");
        assert_eq!(git_switch(&f.root, "main", Trust::Desktop).unwrap().current, "main");
        assert!(git_switch(&f.root, "--orphan", Trust::Desktop).unwrap_err().contains("no local branch"));
        assert!(git_switch(&f.root, "missing", Trust::Desktop).unwrap_err().contains("no local branch"));

        // A change that the other branch would overwrite stops the switch; nothing is lost.
        fs::write(f.root.join("note.txt"), "on main").unwrap();
        f.git(&["add", "note.txt"]);
        f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Note"]);
        f.git(&["switch", "feature"]);
        fs::write(f.root.join("note.txt"), "draft").unwrap();
        assert!(git_switch(&f.root, "main", Trust::Desktop).is_err());
        assert_eq!(git_branches(&f.root, Trust::Desktop).unwrap().current, "feature");
        assert_eq!(fs::read_to_string(f.root.join("note.txt")).unwrap(), "draft");
    }

    /// Round 24: project reads never follow a symlink to `/dev/zero` or block on a FIFO.
    #[cfg(unix)]
    #[test]
    fn read_regular_refuses_links_fifos_and_oversized_files() {
        use std::io::ErrorKind;
        let f = Fixture::new(false);
        let file = f.root.join("AGENTS.md");
        assert_eq!(read_regular(&file, 16).unwrap_err().kind(), ErrorKind::NotFound);
        fs::write(&file, "rules").unwrap();
        assert_eq!(read_regular(&file, 16).unwrap(), b"rules");
        assert_eq!(read_regular(&file, 5).unwrap(), b"rules", "exactly the limit");
        assert_eq!(read_regular(&file, 4).unwrap_err().kind(), ErrorKind::InvalidData);
        let zero = f.root.join("zero.md");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        assert_eq!(read_regular(&zero, 1 << 20).unwrap_err().kind(), ErrorKind::InvalidInput);
        let linked = f.root.join("CLAUDE.md");
        std::os::unix::fs::symlink(&file, &linked).unwrap();
        assert_eq!(read_regular(&linked, 16).unwrap_err().kind(), ErrorKind::InvalidInput, "a symlink is never followed");
        assert_eq!(read_regular_target(&linked, 16).unwrap(), b"rules", "unless asked, to a regular file");
        assert_eq!(read_regular_target(&zero, 1 << 20).unwrap_err().kind(), ErrorKind::InvalidInput, "never to a device");
        let fifo = f.root.join("fifo.md");
        let c_path = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let started = Instant::now();
        assert_eq!(read_regular(&fifo, 16).unwrap_err().kind(), ErrorKind::InvalidInput);
        let fifo_link = f.root.join("fifo-link.md");
        std::os::unix::fs::symlink(&fifo, &fifo_link).unwrap();
        assert_eq!(read_regular_target(&fifo_link, 16).unwrap_err().kind(), ErrorKind::InvalidInput);
        assert!(started.elapsed() < Duration::from_secs(2), "a FIFO never blocks");
        assert_eq!(read_regular(&f.root, 16).unwrap_err().kind(), ErrorKind::InvalidInput, "a directory");
    }

    /// Round 24: a pull request's default base is the base remote's HEAD, not `origin`'s.
    #[test]
    fn pull_base_default_reads_the_base_remotes_head() {
        let f = Fixture::new(true);
        f.git(&["remote", "add", "origin", "git@github.com:me/fork.git"]);
        assert_eq!(pull_base_default(&f.root, Trust::Desktop), None, "no HEAD ref: the caller falls back");
        f.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        f.git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
        assert_eq!(pull_base_default(&f.root, Trust::Desktop).as_deref(), Some("main"), "origin alone");
        f.git(&["remote", "add", "upstream", "https://github.com/up/stream.git"]);
        assert_eq!(pull_base_default(&f.root, Trust::Desktop), None, "upstream has no HEAD: not origin's");
        f.git(&["update-ref", "refs/remotes/upstream/develop", "HEAD"]);
        f.git(&["symbolic-ref", "refs/remotes/upstream/HEAD", "refs/remotes/upstream/develop"]);
        assert_eq!(pull_base_default(&f.root, Trust::Desktop).as_deref(), Some("develop"), "the fork's upstream");
        assert_eq!(git_branches(&f.root, Trust::Desktop).unwrap().default_branch, "main", "the desktop's list is unchanged");
        assert_eq!(remote_head(&f.root, "-x", Trust::Desktop), None);
    }

    #[test]
    fn worktree_lifecycle_reports_state_and_removes_only_clean_checkouts() {
        let f = Fixture::new(true);
        fs::write(f.root.join("base.txt"), "base").unwrap();
        git_stage(&f.root, vec!["base.txt".into()], true, Trust::Desktop).unwrap();
        git_commit(&f.root, "Base commit".into(), Trust::Desktop).unwrap();
        let branches = git_branches(&f.root, Trust::Desktop).unwrap();
        assert!(!branches.current.is_empty());
        assert!(branches.branches.contains(&branches.current));
        assert_eq!(branches.default_branch, "main");

        // A start point is honored, an existing branch can be reused, and a duplicate is explained.
        let created = create_worktree_with(&f.root, "lifecycle", Some(&branches.current), false).unwrap();
        assert_eq!(created.branch, "pandacode/lifecycle");
        let duplicate = create_worktree_with(&f.root, "lifecycle", None, false).unwrap_err();
        assert!(duplicate.contains("already exists"), "{duplicate}");
        assert!(create_worktree_with(&f.root, "lifecycle", None, true).is_err(), "branch is checked out");
        assert!(create_worktree_with(&f.root, "ghost", None, true).unwrap_err().contains("does not exist"));
        assert!(create_worktree_with(&f.root, "bad-base", Some("nope"), false).unwrap_err().contains("not found"));

        let status = worktree_status(&f.root, &created.path, Some(&created.branch), Trust::Desktop).unwrap();
        assert!(status.exists && status.clean && status.merged && !status.has_upstream);
        assert_eq!(status.branch, "pandacode/lifecycle");

        // Dirty checkouts are never removed; the status says why.
        fs::write(created.path.join("wip.txt"), "unsaved").unwrap();
        let dirty = worktree_status(&f.root, &created.path, None, Trust::Desktop).unwrap();
        assert!(!dirty.clean && dirty.changes == 1);
        assert!(remove_worktree(&f.root, &created.path, None, true).is_err());
        assert!(created.path.is_dir());
        fs::remove_file(created.path.join("wip.txt")).unwrap();

        // An unmerged branch survives removal; a merged one is deleted.
        fs::write(created.path.join("feature.txt"), "feature").unwrap();
        git_stage(&created.path, vec!["feature.txt".into()], true, Trust::Desktop).unwrap();
        git_commit(&created.path, "Feature commit".into(), Trust::Desktop).unwrap();
        assert!(!worktree_status(&f.root, &created.path, None, Trust::Desktop).unwrap().merged);
        let removal = remove_worktree(&f.root, &created.path, Some("pandacode/lifecycle"), true).unwrap();
        assert!(removal.removed && !removal.branch_deleted);
        assert!(removal.note.contains("kept"), "{}", removal.note);
        assert!(!created.path.exists());
        assert!(ref_exists(&Gate::Open, &f.root, "refs/heads/pandacode/lifecycle").unwrap());

        // The branch can come back at the same path, then go for good once merged.
        let restored = recreate_worktree(&f.root, &created.path, Some("pandacode/lifecycle")).unwrap();
        assert_eq!(restored, created.path);
        assert_eq!(git_status(&restored, Trust::Desktop).unwrap().branch, "pandacode/lifecycle");
        checked(run_git(&f.root, &["merge", "--no-edit", "pandacode/lifecycle"], 16 * 1024, false).unwrap()).unwrap();
        assert!(worktree_status(&f.root, &restored, None, Trust::Desktop).unwrap().merged);
        let removal = remove_worktree(&f.root, &restored, None, true).unwrap();
        assert!(removal.removed && removal.branch_deleted && removal.note.is_empty());
        assert!(!ref_exists(&Gate::Open, &f.root, "refs/heads/pandacode/lifecycle").unwrap());
        assert!(remove_worktree(&f.root, &f.root, None, false).is_err());
    }

    #[test]
    fn missing_worktree_folder_is_recognized_and_recreated_from_the_registry() {
        let f = Fixture::new(true);
        let created = create_worktree_with(&f.root, "vanished", None, false).unwrap();
        let registered = worktree_entry(&Gate::Open, &f.root, &created.path).unwrap().unwrap();
        assert_eq!(registered.branch.as_deref(), Some("pandacode/vanished"));
        assert!(!registered.prunable);
        fs::remove_dir_all(&created.path).unwrap();
        let registered = worktree_entry(&Gate::Open, &f.root, &created.path).unwrap().unwrap();
        assert_eq!(registered.branch.as_deref(), Some("pandacode/vanished"));
        assert!(registered.prunable);
        let unrelated = f.base.join("unrelated").join(created.path.file_name().unwrap());
        assert!(worktree_entry(&Gate::Open, &f.root, &unrelated).unwrap().is_none());
        let status = worktree_status(&f.root, &created.path, None, Trust::Desktop).unwrap();
        assert!(!status.exists);
        assert_eq!(status.branch, "pandacode/vanished", "branch comes from git worktree list");
        let restored = recreate_worktree(&f.root, &created.path, None).unwrap();
        assert!(restored.join(".git").is_file());
        let removal = remove_worktree(&f.root, &restored, None, false).unwrap();
        assert!(removal.removed && !removal.branch_deleted);
        assert!(ref_exists(&Gate::Open, &f.root, "refs/heads/pandacode/vanished").unwrap());
    }

    #[test]
    fn worktree_preserves_explicit_current_and_legacy_prefixes() {
        let f = Fixture::new(true);
        // Historical branch and path prefixes remain supported after a rename.
        for prefix in ["pandacode", "kingcode", "codex"] {
            let branch = format!("{prefix}/existing-convention");
            let path = create_worktree(&f.root, branch.clone()).unwrap();
            assert_eq!(git_status(&path, Trust::Desktop).unwrap().branch, branch);
            assert_eq!(
                path,
                f.base
                    .join(format!("project-worktrees/{prefix}-existing-convention"))
            );
            assert_eq!(
                legacy_worktree_parent(&path, std::slice::from_ref(&f.root)),
                Some(f.root.clone())
            );
        }
    }
    #[test]
    fn worktree_creates_an_isolated_task_in_the_same_project_and_survives_restart() {
        use crate::storage::Store;
        use std::sync::{Arc, Mutex};
        let fixture = Fixture::new(true);
        fs::write(fixture.root.join("checkout.txt"), "main checkout").unwrap();
        fixture.git(&["add", "checkout.txt"]);
        fixture.git(&[
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "-m",
            "Track checkout",
        ]);
        let database = fixture.base.join("store.sqlite");
        let store = Arc::new(Mutex::new(Store::open(&database).unwrap()));
        let (project, source) = {
            let store = store.lock().unwrap();
            let project = store.add_project(&fixture.root).unwrap();
            let source = store
                .create_session(&project.id, "codex", "gpt-5.6-sol", "full")
                .unwrap();
            let source = store
                .set_reasoning_effort(&source.id, Some("high"))
                .unwrap();
            store
                .record_context_usage(
                    &source.id,
                    &crate::storage::ContextUsage {
                        used_tokens: 30_000,
                        context_window: Some(200_000),
                    },
                )
                .unwrap();
            store
                .message(&source.id, "user", "Existing conversation")
                .unwrap();
            store.resume(&source.id, "existing-remote-session").unwrap();
            (project, source)
        };
        let task = crate::create_worktree_task(&store, &source.id, "isolated-task".into()).unwrap();
        let path = PathBuf::from(task.worktree_path.as_ref().unwrap());
        assert_ne!(task.id, source.id);
        assert_eq!(task.project_id, project.id);
        assert_eq!(task.provider, source.provider);
        assert_eq!(task.model, source.model);
        assert_eq!(task.reasoning_effort.as_deref(), Some("high"));
        assert!(task.context_usage.is_none());
        assert_eq!(task.mode, "full");
        assert!(task.resume_id.is_none());
        fs::write(path.join("checkout.txt"), "worktree checkout").unwrap();
        {
            let store = store.lock().unwrap();
            assert_eq!(store.projects().unwrap().len(), 1);
            assert_eq!(store.sessions().unwrap().len(), 2);
            assert!(store.messages(&task.id, None).unwrap().is_empty());
            assert_eq!(
                store.session(&source.id).unwrap().resume_id.as_deref(),
                Some("existing-remote-session")
            );
            let worktree_root = store.workspace_root(&project.id, Some(&task.id)).unwrap();
            let main_root = store.workspace_root(&project.id, Some(&source.id)).unwrap();
            assert_eq!(
                read_file(&worktree_root, "checkout.txt".into()).unwrap(),
                "worktree checkout"
            );
            assert_eq!(
                read_file(&main_root, "checkout.txt".into()).unwrap(),
                "main checkout"
            );
            assert_eq!(
                store.workspace_root(&project.id, None).unwrap(),
                fixture.root
            );
            assert_eq!(
                git_status(&worktree_root, Trust::Desktop).unwrap().branch,
                "pandacode/isolated-task"
            );
            assert_eq!(git_status(&main_root, Trust::Desktop).unwrap().branch, "main");
            git_stage(&worktree_root, vec!["checkout.txt".into()], true, Trust::Desktop).unwrap();
            assert_eq!(git_status(&worktree_root, Trust::Desktop).unwrap().files[0].index, "M");
            assert!(git_status(&main_root, Trust::Desktop).unwrap().files.is_empty());
            git_commit(&worktree_root, "Change worktree checkout".into(), Trust::Desktop).unwrap();
        }
        let nested = crate::create_worktree_task(&store, &task.id, "nested-task".into()).unwrap();
        assert_eq!(nested.project_id, project.id);
        assert_eq!(nested.reasoning_effort.as_deref(), Some("high"));
        assert!(nested.context_usage.is_none());
        assert_eq!(
            read_file(
                Path::new(nested.worktree_path.as_ref().unwrap()),
                "checkout.txt".into()
            )
            .unwrap(),
            "worktree checkout"
        );
        assert_eq!(store.lock().unwrap().projects().unwrap().len(), 1);
        drop(store);
        let reopened = Store::open(&database).unwrap();
        assert_eq!(
            reopened
                .session(&task.id)
                .unwrap()
                .reasoning_effort
                .as_deref(),
            Some("high")
        );
        assert!(reopened.session(&task.id).unwrap().context_usage.is_none());
        assert_eq!(
            reopened.session(&task.id).unwrap().worktree_path,
            task.worktree_path
        );
        assert_eq!(
            reopened
                .workspace_root(&project.id, Some(&nested.id))
                .unwrap(),
            PathBuf::from(nested.worktree_path.unwrap())
        );
    }

    #[test]
    fn worktree_task_rejects_project_reassignment_mismatched_context_and_missing_checkout() {
        use crate::storage::Store;
        use std::sync::{Arc, Mutex};
        let fixture = Fixture::new(true);
        let store = Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap()));
        let source = {
            let store = store.lock().unwrap();
            let project = store.add_project(&fixture.root).unwrap();
            store
                .create_session(&project.id, "claude", "sonnet", "ask")
                .unwrap()
        };
        let task = crate::create_worktree_task(&store, &source.id, "guarded-task".into()).unwrap();
        {
            let store = store.lock().unwrap();
            let other = store.add_project(&fixture.base).unwrap();
            assert!(store
                .workspace_root(&other.id, Some(&task.id))
                .unwrap_err()
                .contains("does not belong"));
            assert!(store
                .configure(&task.id, "kimi", "other-model", Some(&other.id))
                .unwrap_err()
                .contains("original project"));
            let unchanged = store.session(&task.id).unwrap();
            assert_eq!(unchanged.provider, "claude");
            assert_eq!(unchanged.model, "sonnet");
            assert_eq!(unchanged.project_id, source.project_id);
            let changed = store
                .configure(&task.id, "kimi", "kimi-code", Some(&source.project_id))
                .unwrap();
            assert_eq!(changed.provider, "kimi");
            assert_eq!(changed.worktree_path, task.worktree_path);
            let metadata_path = Path::new(task.worktree_path.as_ref().unwrap()).join(".git");
            let metadata = fs::read(&metadata_path).unwrap();
            fs::remove_file(&metadata_path).unwrap();
            assert!(store
                .workspace_root(&source.project_id, Some(&task.id))
                .unwrap_err()
                .contains("Git metadata is missing"));
            fs::write(metadata_path, metadata).unwrap();
            fs::remove_dir_all(task.worktree_path.as_ref().unwrap()).unwrap();
            assert!(store
                .workspace_root(&source.project_id, Some(&task.id))
                .unwrap_err()
                .contains("Worktree folder is unavailable"));
            assert_eq!(
                store
                    .workspace_root(&source.project_id, Some(&source.id))
                    .unwrap(),
                fixture.root
            );
        }
        assert!(
            crate::create_worktree_task(&store, &task.id, "missing-parent".into())
                .unwrap_err()
                .contains("Worktree folder is unavailable")
        );
        assert_eq!(store.lock().unwrap().sessions().unwrap().len(), 2);
        assert!(!fixture
            .base
            .join("project-worktrees/pandacode-missing-parent")
            .exists());
    }

    #[test]
    fn legacy_worktree_projects_migrate_without_losing_history_or_touching_files() {
        use crate::storage::Store;
        let fixture = Fixture::new(true);
        let first_path = create_worktree(&fixture.root, "kingcode/legacy-task".into()).unwrap();
        let empty_path = create_worktree(&fixture.root, "kingcode/empty-task".into()).unwrap();
        fs::write(first_path.join("unsaved.txt"), "keep uncommitted work").unwrap();
        let database = fixture.base.join("legacy.sqlite");
        let (main, task, legacy_id);
        {
            let store = Store::open(&database).unwrap();
            main = store.add_project(&fixture.root).unwrap();
            let legacy = store.add_project(&first_path).unwrap();
            legacy_id = legacy.id.clone();
            store.add_project(&empty_path).unwrap();
            task = store
                .create_session(&legacy.id, "codex", "gpt-5.6-sol", "plan")
                .unwrap();
            store
                .update(
                    &task.id,
                    Some("Keep this title".into()),
                    Some(true),
                    None,
                    None,
                )
                .unwrap();
            store
                .message(&task.id, "user", "Keep this conversation")
                .unwrap();
            store.resume(&task.id, "keep-provider-resume").unwrap();
            // Recreate the last released schema to exercise the real upgrade.
            store
                .db
                .execute_batch(
                    "DROP INDEX IF EXISTS sessions_active_goal; DROP INDEX IF EXISTS sessions_worktree; ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms; ALTER TABLE sessions DROP COLUMN worktree_path; PRAGMA user_version=3;",
                )
                .unwrap();
        }
        {
            let store = Store::open(&database).unwrap();
            assert_eq!(store.projects().unwrap().len(), 1);
            assert_eq!(store.projects().unwrap()[0].id, main.id);
            assert!(store.project(&legacy_id).is_err());
            let migrated = store.session(&task.id).unwrap();
            assert_eq!(migrated.project_id, main.id);
            assert_eq!(migrated.worktree_path.as_deref(), first_path.to_str());
            assert_eq!(migrated.title, "Keep this title");
            // There is no archive: an archived task is settled when the store opens.
            assert!(!migrated.archived);
            assert_eq!(migrated.task_stage, "completed");
            assert_eq!(migrated.mode, "plan");
            assert_eq!(migrated.resume_id.as_deref(), Some("keep-provider-resume"));
            assert_eq!(
                store.messages(&task.id, None).unwrap()[0].content,
                "Keep this conversation"
            );
            let empty = store
                .sessions()
                .unwrap()
                .into_iter()
                .find(|session| session.worktree_path.as_deref() == empty_path.to_str())
                .unwrap();
            assert_eq!(empty.project_id, main.id);
            assert!(store.messages(&empty.id, None).unwrap().is_empty());
            assert_eq!(
                fs::read_to_string(first_path.join("unsaved.txt")).unwrap(),
                "keep uncommitted work"
            );
            assert_eq!(
                git_status(&empty_path, Trust::Desktop).unwrap().branch,
                "kingcode/empty-task"
            );
        }
        let reopened = Store::open(&database).unwrap();
        assert_eq!(reopened.projects().unwrap().len(), 1);
        assert_eq!(reopened.sessions().unwrap().len(), 2);
        assert_eq!(reopened.session(&task.id).unwrap().id, task.id);
    }

    #[test]
    fn nested_legacy_worktrees_migrate_directly_to_main_before_or_after_v4_in_any_order() {
        use crate::storage::Store;
        for old_version in [3, 4] {
            for reverse_order in [false, true] {
                let fixture = Fixture::new(true);
                let new_path = create_worktree(&fixture.root, "kingcode/New".into()).unwrap();
                let yo_path = create_worktree(&new_path, "kingcode/Yo".into()).unwrap();
                fs::write(yo_path.join("draft.txt"), "preserve nested changes").unwrap();
                let database = fixture.base.join("nested.sqlite");
                let (main, new_task, yo_task);
                {
                    let store = Store::open(&database).unwrap();
                    main = store.add_project(&fixture.root).unwrap();
                    let new_project = if old_version == 3 {
                        store.add_project(&new_path).unwrap()
                    } else {
                        main.clone()
                    };
                    let yo_project = store.add_project(&yo_path).unwrap();
                    if old_version == 3 {
                        store
                            .db
                            .execute(
                                "UPDATE projects SET name=?2 WHERE id=?1",
                                [
                                    new_project.id.as_str(),
                                    if reverse_order { "Z-New" } else { "A-New" },
                                ],
                            )
                            .unwrap();
                    }
                    store
                        .db
                        .execute(
                            "UPDATE projects SET name=?2 WHERE id=?1",
                            [
                                yo_project.id.as_str(),
                                if reverse_order { "A-Yo" } else { "Z-Yo" },
                            ],
                        )
                        .unwrap();
                    new_task = store
                        .create_session(&new_project.id, "codex", "default", "ask")
                        .unwrap();
                    yo_task = store
                        .create_session(&yo_project.id, "claude", "sonnet", "plan")
                        .unwrap();
                    store
                        .message(&yo_task.id, "user", "Keep nested history")
                        .unwrap();
                    store.resume(&yo_task.id, "nested-resume").unwrap();
                    if old_version == 3 {
                        store.db.execute_batch("DROP INDEX IF EXISTS sessions_active_goal; DROP INDEX IF EXISTS sessions_worktree; ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms; ALTER TABLE sessions DROP COLUMN worktree_path; PRAGMA user_version=3;").unwrap();
                    } else {
                        // Match an installed v4 build: New is already a task,
                        // while its nested Yo checkout remains a project.
                        store
                            .db
                            .execute(
                                "UPDATE sessions SET worktree_path=?2 WHERE id=?1",
                                [&new_task.id, new_path.to_str().unwrap()],
                            )
                            .unwrap();
                        store
                            .db
                            .execute_batch("DROP INDEX IF EXISTS sessions_active_goal; ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms;")
                            .unwrap();
                        store.db.pragma_update(None, "user_version", 4).unwrap();
                    }
                }
                {
                    let store = Store::open(&database).unwrap();
                    assert_eq!(
                        store.projects().unwrap().len(),
                        1,
                        "v{old_version}, reverse={reverse_order}"
                    );
                    assert_eq!(store.projects().unwrap()[0].id, main.id);
                    assert_eq!(store.sessions().unwrap().len(), 2);
                    for (task, path) in [(&new_task, &new_path), (&yo_task, &yo_path)] {
                        let migrated = store.session(&task.id).unwrap();
                        assert_eq!(migrated.project_id, main.id);
                        assert_eq!(migrated.worktree_path.as_deref(), path.to_str());
                        assert_eq!(
                            store.workspace_root(&main.id, Some(&task.id)).unwrap(),
                            *path
                        );
                    }
                    assert_eq!(
                        store.session(&yo_task.id).unwrap().resume_id.as_deref(),
                        Some("nested-resume")
                    );
                    assert_eq!(
                        store.messages(&yo_task.id, None).unwrap()[0].content,
                        "Keep nested history"
                    );
                    assert_eq!(
                        fs::read_to_string(yo_path.join("draft.txt")).unwrap(),
                        "preserve nested changes"
                    );
                    assert_eq!(
                        store
                            .db
                            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                            .unwrap(),
                        crate::storage::SCHEMA_VERSION
                    );
                }
                let reopened = Store::open(&database).unwrap();
                assert_eq!(reopened.projects().unwrap().len(), 1);
                assert_eq!(reopened.sessions().unwrap().len(), 2);
            }
        }
    }

    #[test]
    fn legacy_migration_ignores_unregistered_roots_custom_paths_and_unrelated_repositories() {
        let fixture = Fixture::new(true);
        let worktree = create_worktree(&fixture.root, "recognized".into()).unwrap();
        assert_eq!(
            legacy_worktree_parent(&worktree, std::slice::from_ref(&fixture.root)),
            Some(fixture.root.clone())
        );
        assert!(legacy_worktree_parent(&worktree, &[]).is_none());
        let custom = fixture.base.join("custom-worktree");
        fixture.git(&["worktree", "add", "-b", "custom", custom.to_str().unwrap()]);
        assert!(legacy_worktree_parent(&custom, std::slice::from_ref(&fixture.root)).is_none());
        let nested_custom = create_worktree(&custom, "nested-custom".into()).unwrap();
        assert!(
            legacy_worktree_parent(&nested_custom, std::slice::from_ref(&fixture.root)).is_none()
        );
        let unrelated = fixture.base.join("project-worktrees/kingcode-unrelated");
        let other = Fixture::new(true);
        other.git(&[
            "worktree",
            "add",
            "-b",
            "different-repository",
            unrelated.to_str().unwrap(),
        ]);
        assert!(legacy_worktree_parent(&unrelated, std::slice::from_ref(&fixture.root)).is_none());
    }


    thread_local! {
        /// Extra environment for every Git call this test thread makes ([`with_test_env`]).
        static TEST_ENV: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
        /// Program and leading arguments of the last Git command `run_git_with` built on this thread.
        static LAST_GIT: std::cell::RefCell<Vec<std::ffi::OsString>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// `command`, recorded as [`LAST_GIT`] (`git_change`).
    pub(super) fn recorded(mut command: Command) -> Command {
        apply_test_env(&mut command);
        command
    }

    /// Applies [`TEST_ENV`] to a Git command built on this thread (`run_git_with` strips
    /// inherited `GIT_*` variables, so a test cannot set them process-wide).
    pub(super) fn apply_test_env(command: &mut Command) {
        LAST_GIT.with(|last| {
            *last.borrow_mut() = std::iter::once(command.get_program()).chain(command.get_args()).map(ToOwned::to_owned).collect();
        });
        TEST_ENV.with(|env| {
            for (key, value) in env.borrow().iter() {
                command.env(key, value);
            }
        });
    }

    /// Runs `body` with `vars` added to every Git call `run_git_with` makes on this thread.
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only lazy-fetch tests
    fn with_test_env<T>(vars: &[(&str, &str)], body: impl FnOnce() -> T) -> T {
        TEST_ENV.with(|env| *env.borrow_mut() = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        let result = body();
        TEST_ENV.with(|env| env.borrow_mut().clear());
        result
    }

    /// No user or system config for the code under test.
    const NO_GLOBAL: [(&str, &str); 2] = [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1")];

    /// A setup Git command with no user or system config.
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only lazy-fetch tests
    fn plain_git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Commits `name` in `dir` and returns the commit id.
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only lazy-fetch tests
    fn commit_file(dir: &Path, name: &str, text: &str) -> String {
        fs::write(dir.join(name), text).unwrap();
        plain_git(dir, &["add", "--", name]);
        plain_git(dir, &["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "commit", "-q", "-m", name]);
        plain_git(dir, &["rev-parse", "HEAD"])
    }

    /// Deletes a loose object, as a partial clone that never fetched it would lack it.
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only lazy-fetch tests
    fn drop_object(dir: &Path, id: &str) {
        let common = plain_git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        fs::remove_file(Path::new(&common).join("objects").join(&id[..2]).join(&id[2..])).unwrap();
    }

    /// Makes the checkout a partial clone of an ssh remote whose `core.sshCommand` (local
    /// config) touches `marker`: any lazy fetch of a missing object would run it.
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only lazy-fetch tests
    fn promisor_with_ssh_marker(dir: &Path, marker: &Path) {
        plain_git(dir, &["config", "core.repositoryFormatVersion", "1"]);
        plain_git(dir, &["config", "remote.origin.url", "ssh://example.invalid/never.git"]);
        plain_git(dir, &["config", "remote.origin.promisor", "true"]);
        plain_git(dir, &["config", "extensions.partialClone", "origin"]);
        plain_git(dir, &["config", "core.sshCommand", &format!("touch '{}'; false", marker.display())]);
    }

    /// Round 9: `git.branches` (and `pull.create`'s default base) sorts branches by commit date,
    /// which in a partial clone lazily fetches a missing commit through the checkout's own
    /// `core.sshCommand`. An untrusted phone's call is refused before Git runs.
    #[cfg(unix)]
    #[test]
    fn untrusted_branches_never_lazy_fetch_through_the_checkouts_ssh_command() {
        let f = Fixture::new(true);
        let marker = f.base.join("ssh-ran");
        plain_git(&f.root, &["switch", "-q", "-c", "side"]);
        let side = commit_file(&f.root, "side.txt", "side\n");
        plain_git(&f.root, &["switch", "-q", "main"]);
        drop_object(&f.root, &side);
        promisor_with_ssh_marker(&f.root, &marker);
        let refused = with_test_env(&NO_GLOBAL, || git_branches(&f.root, Trust::phone(false))).unwrap_err();
        assert!(refused.contains("core.sshcommand"), "{refused}");
        assert!(!marker.exists(), "no lazy fetch from the phone");
        // The reproduction: the desktop's own call does fetch (and so runs the command).
        let _ = with_test_env(&NO_GLOBAL, || git_branches(&f.root, Trust::Desktop));
        assert!(marker.exists(), "the setup really triggers a lazy fetch");
    }

    /// Round 9: `worktree.status` reads the worktree's HEAD (status, rev-list, merge-base),
    /// which in a partial clone lazily fetches a missing commit.
    #[cfg(unix)]
    #[test]
    fn untrusted_worktree_status_never_lazy_fetches() {
        let f = Fixture::new(true);
        let marker = f.base.join("ssh-ran");
        let created = create_worktree_with(&f.root, "pandacode/lazy", None, false).unwrap();
        let head = commit_file(&created.path, "lazy.txt", "lazy\n");
        drop_object(&f.root, &head);
        promisor_with_ssh_marker(&f.root, &marker);
        let refused = with_test_env(&NO_GLOBAL, || worktree_status(&f.root, &created.path, None, Trust::phone(false))).unwrap_err();
        assert!(refused.contains("core.sshcommand"), "{refused}");
        assert!(!marker.exists(), "no lazy fetch from the phone");
        let _ = with_test_env(&NO_GLOBAL, || worktree_status(&f.root, &created.path, None, Trust::Desktop));
        assert!(marker.exists(), "the setup really triggers a lazy fetch");
    }

    /// A worktree with a tracked file under a clean filter (local config) that touches `marker`,
    /// its file rewritten unchanged so the next status has to run the filter to compare it.
    #[cfg_attr(not(unix), allow(dead_code))] // used by the Unix-only lazy-fetch tests
    fn filtered_worktree(f: &Fixture, marker: &Path, branch: &str) -> Worktree {
        fs::write(f.root.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        plain_git(&f.root, &["add", ".gitattributes"]);
        commit_file(&f.root, "a.txt", "same\n");
        let created = create_worktree_with(&f.root, branch, None, false).unwrap();
        plain_git(&f.root, &["config", "filter.x.clean", &format!("touch '{}'; cat", marker.display())]);
        std::thread::sleep(Duration::from_millis(20));
        fs::write(created.path.join("a.txt"), "same\n").unwrap();
        created
    }

    /// Round 9: `worktree.status` runs `git status` in the checkout, which runs clean filters;
    /// an untrusted phone's switches them off.
    #[cfg(unix)]
    #[test]
    fn untrusted_worktree_status_switches_clean_filters_off() {
        let f = Fixture::new(true);
        let marker = f.base.join("filter-ran");
        let created = filtered_worktree(&f, &marker, "pandacode/filtered");
        let status = with_test_env(&NO_GLOBAL, || worktree_status(&f.root, &created.path, None, Trust::phone(false))).unwrap();
        assert!(status.exists && status.clean, "{status:?}");
        assert!(!marker.exists(), "no clean filter ran for the phone");
        with_test_env(&NO_GLOBAL, || worktree_status(&f.root, &created.path, None, Trust::Desktop)).unwrap();
        assert!(marker.exists(), "the setup really runs the filter");
    }

    /// Round 9: `worktree.remove` runs a status inside the checkout (clean filters) and
    /// `branch -d` reads commits; an untrusted phone's is refused before either.
    #[cfg(unix)]
    #[test]
    fn untrusted_worktree_remove_refuses_a_filtered_checkout() {
        let f = Fixture::new(true);
        let marker = f.base.join("filter-ran");
        let created = filtered_worktree(&f, &marker, "pandacode/doomed");
        let refused = with_test_env(&NO_GLOBAL, || remove_worktree_for(&f.root, &created.path, None, true, Trust::phone(false))).unwrap_err();
        assert!(refused.contains("filter.x.clean") && refused.contains("Full access"), "{refused}");
        assert!(created.path.exists() && !marker.exists(), "nothing removed, no filter ran");
        let removed = with_test_env(&NO_GLOBAL, || remove_worktree_for(&f.root, &created.path, None, false, Trust::phone(true))).unwrap();
        assert!(removed.removed, "the switch on removes it as the desktop does");
    }

    /// Round 9: only gc's thresholds and expiry times are inert (`gc.recentObjectsHook` is a
    /// shell command), and `core.worktree` is no longer vouched for.
    #[test]
    fn gc_allowlist_is_narrow() {
        for key in ["gc.auto", "gc.autoPackLimit", "gc.autoDetach", "gc.reflogExpire", "gc.pruneExpire", "gc.worktreePruneExpire", "gc.packRefs", "gc.aggressiveDepth", "gc.bigPackThreshold", "gc.logExpiry"] {
            assert!(config_entry_is_inert(key, "1"), "{key}");
        }
        for key in ["gc.recentObjectsHook", "gc.recentobjectshook", "gc.cruftPacks", "gc.x.recentObjectsHook", "core.worktree"] {
            assert!(!config_entry_is_inert(key, "touch /tmp/never"), "{key}");
        }
    }

    /// Round 9: a local `gc.recentObjectsHook` refuses an untrusted commit, and auto
    /// maintenance never runs for one even when the user's own config would gc (and run a
    /// hook) after every commit.
    #[cfg(unix)]
    #[test]
    fn untrusted_commits_never_run_gc_hooks() {
        let f = Fixture::new(true);
        let marker = f.base.join("gc-hook-ran");
        let hook = format!("touch '{}'", marker.display());
        plain_git(&f.root, &["config", "gc.recentObjectsHook", &hook]);
        fs::write(f.root.join("one.txt"), "one\n").unwrap();
        plain_git(&f.root, &["add", "one.txt"]);
        let refused = with_test_env(&NO_GLOBAL, || git_commit(&f.root, "One".into(), Trust::phone(false))).unwrap_err();
        assert!(refused.contains("gc.recentobjectshook"), "{refused}");
        plain_git(&f.root, &["config", "--unset", "gc.recentObjectsHook"]);

        // Enough loose objects in objects/17 for `gc --auto` with gc.auto=1.
        let blobs = f.base.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        let paths: Vec<String> = (0..2000)
            .map(|n| {
                let path = blobs.join(format!("{n}"));
                fs::write(&path, format!("loose object {n}\n")).unwrap();
                path.display().to_string()
            })
            .collect();
        let mut hash = Command::new("git")
            .arg("-C")
            .arg(&f.root)
            .args(["hash-object", "-w", "--stdin-paths"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::io::Write::write_all(hash.stdin.as_mut().unwrap(), paths.join("\n").as_bytes()).unwrap();
        drop(hash.stdin.take());
        assert!(hash.wait().unwrap().success());
        let global = f.base.join("global.gitconfig");
        fs::write(
            &global,
            // pruneExpire=now: gc only asks the hook about objects it is about to delete.
            format!("[maintenance]\n\tstrategy = gc\n\tauto = true\n[gc]\n\tauto = 1\n\tautoDetach = false\n\tpruneExpire = now\n\trecentObjectsHook = {hook}\n"),
        )
        .unwrap();
        let global = global.display().to_string();
        let env = [("GIT_CONFIG_GLOBAL", global.as_str()), ("GIT_CONFIG_NOSYSTEM", "1")];
        with_test_env(&env, || git_commit(&f.root, "Phone".into(), Trust::phone(false))).unwrap();
        assert!(!marker.exists(), "no auto gc (and no gc hook) after a phone commit");
        fs::write(f.root.join("two.txt"), "two\n").unwrap();
        plain_git(&f.root, &["add", "two.txt"]);
        with_test_env(&env, || git_commit(&f.root, "Desktop".into(), Trust::Desktop)).unwrap();
        assert!(marker.exists(), "the setup really runs gc and its hook after a desktop commit");
    }

    /// Round 9: the Git a tool like `gh` runs on an untrusted phone's behalf gets the closed
    /// gate's overrides as environment config, which outranks the checkout's own config: no
    /// hook runs, and fsmonitor, `ext::`/`file://` and auto maintenance stay off.
    #[test]
    fn tools_running_git_for_an_untrusted_phone_inherit_the_closed_gate() {
        assert!(tool_git_env(Trust::Desktop).is_empty());
        assert!(tool_git_env(Trust::phone(true)).is_empty());
        let env = tool_git_env(Trust::phone(false));
        for (key, value) in UNTRUSTED_ENV {
            assert!(env.iter().any(|(k, v)| k == key && v == value), "{key}");
        }
        let f = Fixture::new(true);
        let marker = f.base.join("hook-ran");
        let hooks = f.base.join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("post-commit");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let hooks_path = hooks.display().to_string();
        for (key, value) in [("core.hooksPath", hooks_path.as_str()), ("core.fsmonitor", "true"), ("protocol.ext.allow", "always"), ("protocol.file.allow", "always"), ("maintenance.auto", "true"), ("gc.auto", "1")] {
            f.git(&["config", key, value]);
        }
        let git = |args: &[&str], env: &[(String, String)]| {
            let output = Command::new("git").arg("-C").arg(&f.root).args(args).envs(NO_GLOBAL).envs(env.iter().cloned()).output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        for (key, value) in TOOL_GIT_CONFIG {
            assert_eq!(git(&["config", "--get", key], &env), value, "{key}");
        }
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "phone"], &env);
        assert!(!marker.exists(), "no hook for the phone's tool");
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "-c", "core.fsmonitor=false", "commit", "-q", "--allow-empty", "-m", "desktop"], &[]);
        assert!(marker.exists(), "the setup really runs the hook without the overrides");
    }

    #[test]
    fn hook_running_commands_go_through_disclaim_when_isolated() {
        crate::disclaim::set_isolated(true);
        let command = isolated_command("git".into(), vec!["commit".into()], "Git hooks").unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(command.get_program(), std::env::current_exe().unwrap().as_os_str());
            assert_eq!(command.get_args().collect::<Vec<_>>(), [crate::disclaim::FLAG, "git", "commit"]);
        }
        crate::disclaim::set_isolated(false);
        assert_eq!(isolated_command("git".into(), Vec::new(), "Git hooks").unwrap().get_program(), "git");
        // Every hooks-running Git call and the turn-end check build through `isolated_command`:
        // no other `Command` is made for Git, and the only plain one is the hooks-off branch.
        let workspace = without_tests(include_str!("workspace.rs"));
        // The one `Command::new("git")` only reads the sanitized PATH to pin Git; it is never spawned.
        assert_eq!(workspace.matches("Command::new(\"git\")").count(), 1);
        assert!(workspace.contains("let mut environment = Command::new(\"git\");\n    crate::child_env::sanitize(&mut environment);"));
        assert_eq!(workspace.matches("Command::new(").count(), 3, "the PATH probe, plain_command and taskkill");
        // No plain Git spawn is allowed: `plain_command` is only its definition and the body of
        // `isolated_command` (which returns it unwrapped while isolation is off).
        assert_eq!(workspace.matches("plain_command(").count(), 2, "its definition and isolated_command's body");
        assert!(workspace.contains("let mut command = isolated_command(program, argv, \"Git\")?;"));
        assert!(!workspace.contains("if commit { isolated_command"));
        for helper in [include_str!("workspace/explorer.rs"), include_str!("workspace/file_search.rs"), include_str!("workspace/text_search.rs")] {
            let helper = without_tests(helper);
            assert!(!helper.contains("Command::new(") && !helper.contains("plain_command("), "workspace/ helpers spawn no Git of their own");
        }
        // A phone's task start (`git_change`) is unattended: isolated while computer use is on.
        assert!(workspace.contains("let unattended = trust != Trust::Desktop || crate::disclaim::scoped_unattended();\n            let command = crate::disclaim::launching_as(unattended, || isolated_command(\"git\".into(), argv, \"Git hooks\"))?;"));
        // jj reads signing and fsmonitor programs from the checkout's config: every call
        // builds through `isolated_command` too.
        let jj = without_tests(include_str!("jj.rs"));
        assert!(!jj.contains("Command::new(") && jj.contains("crate::workspace::isolated_command(\"jj\".into(), argv, \"Jujutsu\")?"));
        // The allowed plain Git spawns outside workspace.rs: `rev-parse` runs no program the
        // checkout names (no hooks, filters or textconv).
        let adapter = without_tests(include_str!("skills/adapter.rs"));
        assert_eq!(adapter.matches("Command::new(").count(), 1);
        assert!(adapter.contains("let mut command = Command::new(\"git\");\n    command.current_dir(root).args([\"rev-parse\", flag]);"));
        let checks = without_tests(include_str!("checks.rs"));
        assert!(!checks.contains("Command::new(") && checks.contains("isolated_command(program, args, &plan.name)?"));
    }

    /// A read-only call (status, add) goes through the trampoline while Isolate agents is on,
    /// since Git runs the checkout's clean/smudge and textconv programs there, and runs plain
    /// Git, unchanged, while it is off.
    #[test]
    fn non_commit_git_calls_are_isolated_only_while_active() {
        let f = Fixture::new(true);
        std::fs::write(f.root.join("a.txt"), "a").unwrap();
        let last = || LAST_GIT.with(|last| last.borrow().clone());
        for args in [&["status", "--porcelain"][..], &["add", "--", "a.txt"]] {
            crate::disclaim::set_isolated(false);
            run_git(&f.root, args, 1 << 16, false).unwrap();
            assert_eq!(last()[0], "git", "{args:?} runs plain Git while isolation is off");
            crate::disclaim::set_isolated(true);
            // The test binary is no trampoline, so the call itself fails; only the command matters.
            let _ = run_git(&f.root, args, 1 << 16, false);
            crate::disclaim::set_isolated(false);
            if cfg!(target_os = "macos") {
                let command = last();
                assert_eq!(command[0], std::env::current_exe().unwrap().into_os_string(), "{args:?}");
                assert_eq!(command[1], crate::disclaim::FLAG, "{args:?}");
            }
        }
    }

    /// A web tab's read (`attended` forced false by `web_server::web_args`) builds every Git
    /// call isolated while computer use is on, as `lib.rs`'s `blocking_as` scopes it; a Desktop
    /// `git_change` (`remote_repo_check`) inside that scope stays isolated too.
    #[test]
    fn unattended_reads_and_desktop_changes_are_isolated() {
        let f = Fixture::new(true);
        std::fs::write(f.root.join("a.txt"), "a").unwrap();
        let last = || LAST_GIT.with(|last| last.borrow().clone());
        type Read = fn(&Path);
        let reads: [(&str, Read); 5] = [
            ("git_status", |root| drop(git_status(root, Trust::Desktop))),
            ("git_diff", |root| drop(git_diff(root, None, false, Trust::Desktop))),
            ("git_compare", |root| drop(git_compare(root, "main", None, Trust::Desktop))),
            ("git_compare_diff", |root| drop(git_compare_diff(root, "main", None, "a.txt", Trust::Desktop))),
            ("remote_repo_check", |root| drop(git_change(root, &["status"], 1 << 16, Duration::from_secs(30), false, Trust::Desktop))),
        ];
        crate::disclaim::set_computer_use(Some(true));
        for (command, read) in &reads {
            let args = crate::web_server::web_args(command, serde_json::json!({ "projectId": "p", "attended": true }));
            let unattended = args["attended"].as_bool() != Some(true);
            assert!(unattended, "{command}");
            LAST_GIT.with(|last| last.borrow_mut().clear());
            crate::disclaim::launching_as(unattended, || read(&f.root));
            if cfg!(target_os = "macos") {
                assert_eq!(last().get(1).map(|a| a.as_os_str()), Some(std::ffi::OsStr::new(crate::disclaim::FLAG)), "{command}");
            }
            // The window's own call (`attended: true`) stays plain Git.
            crate::disclaim::launching_as(false, || read(&f.root));
            assert_eq!(last()[0], "git", "{command}");
        }
        crate::disclaim::set_computer_use(None);
    }

    /// While computer use is on, an attended desktop read outside any scope stays a plain `git`
    /// spawn; the same read inside a `disclaim::unattended` dispatch goes through the trampoline.
    /// Current-thread runtime: computer use and `LAST_GIT` are thread-locals.
    #[tokio::test]
    async fn attended_desktop_reads_stay_plain_git_while_computer_use_is_on() {
        let f = Fixture::new(true);
        let last = || LAST_GIT.with(|last| last.borrow().clone());
        crate::disclaim::set_computer_use(Some(true));
        LAST_GIT.with(|last| last.borrow_mut().clear());
        let _ = git_status(&f.root, Trust::Desktop);
        let attended = last();
        LAST_GIT.with(|last| last.borrow_mut().clear());
        crate::disclaim::unattended(async { drop(git_status(&f.root, Trust::Desktop)) }).await;
        let unattended = last();
        crate::disclaim::set_computer_use(None);
        assert_eq!(attended.first().map(|a| a.as_os_str()), Some(std::ffi::OsStr::new("git")), "attended read runs plain Git");
        if cfg!(target_os = "macos") {
            assert_eq!(unattended.first(), Some(&std::env::current_exe().unwrap().into_os_string()), "unattended read uses the trampoline");
            assert_eq!(unattended.get(1).map(|a| a.as_os_str()), Some(std::ffi::OsStr::new(crate::disclaim::FLAG)));
        }
    }

    /// Every plain `git`/`jj` spawn in the non-test code of `src-tauri/src`. Git and jj run
    /// hooks, filters, fsmonitor and signing programs the checkout's config names, so a call
    /// in a user checkout builds through `isolated_command`; a plain one must be listed here.
    #[test]
    fn plain_git_and_jj_spawns_are_only_the_allowed_ones() {
        const ALLOWED: [(&str, &str, usize); 4] = [
            // Only reads the sanitized PATH to pin Git; never spawned.
            ("workspace.rs", "Command::new(\"git\")", 1),
            // `rev-parse` runs no program the checkout names.
            ("skills/adapter.rs", "Command::new(\"git\")", 1),
            // `config --global --get` with no checkout: reads the user's global config only.
            ("cloud_agents/credentials.rs", "Command::new(\"git\")", 1),
            // `config`/`var` reads with `core.fsmonitor=false`; runs no hooks or filters.
            ("local_models/tools/git.rs", "Command::new(\"git\")", 1),
        ];
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        walk(&src, &mut files);
        assert!(files.len() > 100, "the scan sees the whole tree");
        let mut found = Vec::new();
        for path in files {
            let relative = path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            let source = std::fs::read_to_string(&path).unwrap();
            if relative.split('/').any(|part| part == "tests" || part == "tests.rs" || part.ends_with("_tests.rs"))
                || source.contains("\n#![cfg(test)]")
                || source.starts_with("#![cfg(test)]")
            {
                continue;
            }
            let code = strip_test_modules(&source);
            for pattern in ["Command::new(\"git\")", "Command::new(\"jj\")"] {
                let count = code.matches(pattern).count();
                if count > 0 {
                    found.push((relative.clone(), pattern, count));
                }
            }
        }
        found.sort();
        let mut allowed: Vec<_> = ALLOWED.iter().map(|(file, pattern, count)| ((*file).to_owned(), *pattern, *count)).collect();
        allowed.sort();
        assert_eq!(found, allowed, "a new plain git/jj spawn must use isolated_command or be allowlisted with a reason");
    }

    /// `source` without its inline `#[cfg(test)]`/`#[cfg(all(test, …))]` modules, by brace
    /// matching that skips string and char literals.
    fn strip_test_modules(source: &str) -> String {
        let mut out = String::new();
        let mut rest = source;
        loop {
            let next = ["#[cfg(test)]", "#[cfg(all(test"].iter().filter_map(|tag| rest.find(tag)).min();
            let Some(at) = next else { break };
            let after = &rest[at..];
            let line_end = after.find('\n').map_or(after.len(), |end| end + 1);
            let item = after[line_end..].trim_start();
            if !(item.starts_with("mod ") && item.split_once('\n').is_some_and(|(line, _)| line.trim_end().ends_with('{'))) {
                out.push_str(&rest[..at + line_end]);
                rest = &rest[at + line_end..];
                continue;
            }
            out.push_str(&rest[..at]);
            let body = &rest[at + line_end..];
            let open = body.find('{').unwrap();
            let bytes = body.as_bytes();
            let (mut depth, mut i, mut end) = (0usize, open, body.len());
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        i += 1;
                        while i < bytes.len() && bytes[i] != b'"' {
                            i += if bytes[i] == b'\\' { 2 } else { 1 };
                        }
                    }
                    b'\'' if bytes.get(i + 2) == Some(&b'\'') => i += 2,
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            rest = &body[end..];
        }
        out.push_str(rest);
        out
    }

    /// The non-test part of a source file.
    fn without_tests(source: &str) -> &str {
        source.find("\n#[cfg(test)]\nmod tests {").map_or(source, |end| &source[..end])
    }

    /// The argument text of every `name(` call in `source`.
    fn call_arguments<'a>(source: &'a str, name: &str) -> Vec<&'a str> {
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(at) = source[from..].find(name) {
            let start = from + at + name.len();
            let preceded = source[..from + at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_');
            from = start;
            if preceded {
                continue;
            }
            let mut depth = 1;
            let mut end = start;
            for (offset, c) in source[start..].char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    end = start + offset;
                    break;
                }
            }
            found.push(&source[start..end]);
        }
        found
    }

    /// Workspace Git helpers PandaConnect code may call: each takes a [`Trust`].
    const TRUST_HELPERS: [&str; 19] = [
        "git_status",
        "git_diff",
        "git_stage",
        "git_discard",
        "git_discard_checked",
        "git_commit",
        "git_push",
        "git_branches",
        "git_switch",
        "current_branch",
        "worktree_status",
        "merge_worktree", "remove_worktree_for", "create_worktree_for", "git_inspect", "refuse_untrusted_programs", "refuse_untrusted_programs_for",
        "git_change", "tool_git_env",
    ];
    /// `lib.rs` helpers the phone's methods call: each takes a [`Trust`] too.
    const LIB_TRUST_HELPERS: [&str; 7] = ["stage_files", "task_branches", "switch_branch", "task_worktree_status", "remove_task_worktree", "merge_task_worktree", "push_and_open_pull"];
    /// Calls PandaConnect code must never make: the untrusted-unaware runners, a raw Git
    /// command, the desktop-only workspace wrappers, and the desktop's own Tauri commands.
    const DESKTOP_ONLY: [&str; 18] = [
        "run_git(", "run_git_bounded(", "run_git_with(", "run_git_inspecting(", "run_git_changing(", "Command::new(\"git\")",
        "workspace::create_worktree_with(", "workspace::remove_worktree(", "workspace::recreate_worktree(",
        "crate::git_status(", "crate::git_diff(", "crate::git_stage(", "crate::git_commit(", "crate::git_push(", "crate::git_branches(",
        "crate::git_switch_branch(", "crate::worktree_status(", "crate::remove_worktree(",
    ];

    /// Round 9: fail closed. Every workspace Git helper a PandaConnect method or the host can
    /// reach takes a `Trust`, every call from `remote/methods`, `remote/host.rs` and
    /// `remote/start.rs` (`task.start` and the team, chat, GitHub and cloud starts built on it)
    /// passes one, and none of them reaches an untrusted-unaware runner or a desktop-only wrapper.
    #[test]
    fn remote_git_calls_always_pass_a_trust() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let workspace = fs::read_to_string(src.join("workspace.rs")).unwrap();
        for helper in TRUST_HELPERS {
            let signature = workspace.find(&format!("fn {helper}(")).unwrap_or_else(|| panic!("{helper} exists"));
            let header = &workspace[signature..signature + workspace[signature..].find('{').unwrap()];
            assert!(header.contains("trust: Trust"), "{helper} takes a Trust: {header}");
        }
        let lib = fs::read_to_string(src.join("lib.rs")).unwrap();
        for helper in LIB_TRUST_HELPERS {
            let signature = lib.find(&format!("fn {helper}(")).unwrap_or_else(|| panic!("{helper} exists"));
            let header = &lib[signature..signature + lib[signature..].find('{').unwrap()];
            assert!(header.contains("trust: workspace::Trust"), "{helper} takes a Trust: {header}");
        }
        let start = fs::read_to_string(src.join("remote/start.rs")).unwrap();
        let start_code = without_tests(&start);
        // The desktop's trust only in `start::git` (the viewer's own checkout, for
        // `remote::mirror`) and the `#[cfg(test)]` wrappers `remote::bench` uses.
        let desktop = start_code.matches("Trust::Desktop").count();
        let test_wrappers = start_code.matches("#[cfg(test)]\npub(crate) fn").count();
        assert_eq!(desktop, 1 + test_wrappers, "remote/start.rs uses the desktop's trust outside start::git");
        assert!(start_code.contains("pub(crate) fn git(root: &Path, args: &[&str], timeout: Duration) -> Result<String> {\n    git_as(root, args, timeout, workspace::Trust::Desktop)"));
        let mut files = vec![src.join("remote/host.rs"), src.join("remote/start.rs")];
        // Every Rust file under `remote/methods`, nested method folders included.
        let mut dirs = vec![src.join("remote/methods")];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path);
                }
            }
        }
        let mut checked_calls = 0;
        for file in files {
            let text = fs::read_to_string(&file).unwrap();
            let code = without_tests(&text);
            let name = file.display().to_string();
            for forbidden in DESKTOP_ONLY {
                assert!(!code.contains(forbidden), "{name} calls {forbidden}");
            }
            for helper in TRUST_HELPERS {
                for args in call_arguments(code, &format!("workspace::{helper}(")) {
                    assert!(args.to_ascii_lowercase().contains("trust"), "{name}: workspace::{helper}({args}) passes no Trust");
                    checked_calls += 1;
                }
            }
            for helper in LIB_TRUST_HELPERS {
                for args in call_arguments(code, &format!("crate::{helper}(")) {
                    assert!(args.to_ascii_lowercase().contains("trust"), "{name}: crate::{helper}({args}) passes no Trust");
                    checked_calls += 1;
                }
            }
        }
        assert!(checked_calls >= 15, "the scan found the phone's Git calls ({checked_calls})");
    }
    // Multi-folder resolution: resolve_in_folders maps an agent- or user-supplied
    // path onto one folder of a task's folder set (storage::RepoFolder as
    // Store::workspace_folders builds it: path is the effective root, worktree
    // records the checkout when one exists).
    use crate::storage::RepoFolder;

    fn repo_folder(path: &Path, label: &str, is_primary: bool) -> RepoFolder {
        RepoFolder {
            path: fs::canonicalize(path).unwrap(),
            label: label.into(),
            is_primary,
            worktree: None,
            branch: None,
        }
    }

    #[test]
    fn resolve_in_folders_routes_relative_input_to_primary_and_absolute_to_its_folder() {
        let f = Fixture::new(false);
        let docs = f.base.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let docs = fs::canonicalize(&docs).unwrap();
        fs::write(f.root.join("app.txt"), "one\n").unwrap();
        fs::write(docs.join("guide.md"), "two\n").unwrap();
        let folders = vec![
            repo_folder(&f.root, "app", true),
            repo_folder(&docs, "docs", false),
        ];
        // Relative input means the primary folder, exactly as a single-root task
        // resolves it today.
        assert_eq!(
            resolve_in_folders(&folders, "app.txt").unwrap(),
            (0, f.root.join("app.txt"))
        );
        // A relative path never reaches an additional folder, even when only that
        // folder holds the file.
        assert_eq!(
            resolve_in_folders(&folders, "guide.md").unwrap(),
            (0, f.root.join("guide.md"))
        );
        // Absolute input resolves inside the one folder that contains it.
        assert_eq!(
            resolve_in_folders(&folders, docs.join("guide.md").to_str().unwrap()).unwrap(),
            (1, docs.join("guide.md"))
        );
        assert_eq!(
            resolve_in_folders(&folders, f.root.join("app.txt").to_str().unwrap()).unwrap(),
            (0, f.root.join("app.txt"))
        );
    }

    #[test]
    fn resolve_in_folders_with_one_folder_behaves_as_scoped_path_does_today() {
        let f = Fixture::new(false);
        fs::write(f.root.join("real.txt"), "x\n").unwrap();
        let folders = vec![repo_folder(&f.root, "app", true)];
        for input in ["real.txt", "./real.txt", "made/up/missing.txt"] {
            assert_eq!(
                resolve_in_folders(&folders, input).unwrap(),
                (0, scoped_path(&f.root, input).unwrap()),
                "single-folder resolution matches today: {input}"
            );
        }
        for input in ["../escape.txt", ".git/config", "", "nul\0byte"] {
            assert_eq!(
                resolve_in_folders(&folders, input).is_err(),
                scoped_path(&f.root, input).is_err(),
                "single-folder refusals match today: {input}"
            );
        }
    }

    #[test]
    fn resolve_in_folders_names_the_task_folders_when_an_absolute_path_matches_none() {
        let f = Fixture::new(false);
        let docs = f.base.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(f.base.join("elsewhere.txt"), "outside every folder\n").unwrap();
        let folders = vec![
            repo_folder(&f.root, "app", true),
            repo_folder(&docs, "docs", false),
        ];
        let error = resolve_in_folders(&folders, f.base.join("elsewhere.txt").to_str().unwrap())
            .unwrap_err();
        assert!(
            error.to_lowercase().contains("outside")
                && error.to_lowercase().contains("folder"),
            "the error names that the path is outside the task's folders: {error}"
        );
    }

    #[test]
    fn resolve_in_folders_refuses_git_directory_paths_in_any_folder() {
        let f = Fixture::new(false);
        let docs = f.base.join("docs");
        fs::create_dir_all(docs.join(".git")).unwrap();
        fs::write(docs.join(".git/config"), "[core]\n").unwrap();
        fs::write(f.root.join(".gitignore"), "ignored names\n").unwrap();
        let folders = vec![
            repo_folder(&f.root, "app", true),
            repo_folder(&docs, "docs", false),
        ];
        assert!(resolve_in_folders(&folders, ".git/config").is_err());
        assert!(resolve_in_folders(&folders, docs.join(".git/config").to_str().unwrap()).is_err());
        // .gitignore is an ordinary file, not the .git directory.
        assert_eq!(
            resolve_in_folders(&folders, ".gitignore").unwrap(),
            (0, f.root.join(".gitignore"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_in_folders_refuses_symlinks_that_escape_their_folder() {
        let f = Fixture::new(false);
        let docs = f.base.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(f.base.join("secret.txt"), "private\n").unwrap();
        std::os::unix::fs::symlink(f.base.join("secret.txt"), docs.join("leak.txt")).unwrap();
        fs::write(docs.join("local.txt"), "safe\n").unwrap();
        std::os::unix::fs::symlink("local.txt", docs.join("stay.txt")).unwrap();
        let folders = vec![
            repo_folder(&f.root, "app", true),
            repo_folder(&docs, "docs", false),
        ];
        assert!(
            resolve_in_folders(&folders, docs.join("leak.txt").to_str().unwrap()).is_err(),
            "a symlink escaping its folder is refused even though the input is absolute"
        );
        let (index, path): (usize, PathBuf) =
            resolve_in_folders(&folders, docs.join("stay.txt").to_str().unwrap())
                .expect("a symlink that stays inside its folder resolves");
        assert_eq!(index, 1);
        assert!(path.starts_with(&docs));
    }

    #[test]
    fn resolve_in_folders_resolves_inside_a_folders_worktree_checkout() {
        let f = Fixture::new(false);
        let checkout = f.base.join("worktrees/docs-task");
        fs::create_dir_all(&checkout).unwrap();
        fs::write(checkout.join("guide.md"), "checked out\n").unwrap();
        let checkout = fs::canonicalize(&checkout).unwrap();
        let folders = vec![
            repo_folder(&f.root, "app", true),
            RepoFolder {
                path: checkout.clone(),
                label: "docs".into(),
                is_primary: false,
                worktree: Some(checkout.clone()),
                branch: Some("task-branch".into()),
            },
        ];
        assert_eq!(
            resolve_in_folders(&folders, checkout.join("guide.md").to_str().unwrap()).unwrap(),
            (1, checkout.join("guide.md"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuse_design_doc_symlink_checks_ancestors_and_leaves() {
        let dir = std::env::temp_dir().join(format!("pandacode-refuse-design-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        let root = fs::canonicalize(&dir).unwrap();
        fs::write(root.join("DESIGN.md"), "# Design\n").unwrap();
        fs::write(root.join("notes.txt"), "hello\n").unwrap();
        std::os::unix::fs::symlink("DESIGN.md", root.join("leaf-link.md")).unwrap();
        std::os::unix::fs::symlink("../DESIGN.md", root.join("sub/nested-link.md")).unwrap();
        std::os::unix::fs::symlink(".", root.join("junc")).unwrap();
        std::os::unix::fs::symlink("notes.txt", root.join("notes-link.txt")).unwrap();

        // Direct DESIGN.md and non-DESIGN.md symlinks pass.
        refuse_design_doc_symlink(&root, &root.join("DESIGN.md")).unwrap();
        refuse_design_doc_symlink(&root, &root.join("notes-link.txt")).unwrap();

        // Leaf, nested, and ancestor-directory symlinks to checkout-root DESIGN.md are refused.
        for path in [
            root.join("leaf-link.md"),
            root.join("sub/nested-link.md"),
            root.join("junc/DESIGN.md"),
        ] {
            assert_eq!(
                refuse_design_doc_symlink(&root, &path).unwrap_err(),
                DESIGN_DOC_SYMLINK,
                "{path:?}"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    // Multi-repo worktree tasks: git at an arbitrary folder (Fixture covers only
    // its own root) and a project whose primary is the fixture's repository plus
    // one folder per extra name (`repo` extras become single-commit repositories,
    // plain extras stay ordinary folders).
    fn git_at(dir: &Path, args: &[&str]) {
        let result = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "git {:?} in {}: {}",
            args,
            dir.display(),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn init_repo_at(path: &Path, file: &str) {
        fs::create_dir_all(path).unwrap();
        git_at(path, &["init", "-b", "main"]);
        git_at(path, &["config", "user.name", "Workspace Tests"]);
        git_at(path, &["config", "user.email", "workspace@example.invalid"]);
        git_at(path, &["config", "commit.gpgSign", "false"]);
        fs::write(path.join(file), "initial\n").unwrap();
        git_at(path, &["add", file]);
        git_at(path, &["-c", "core.hooksPath=/dev/null", "commit", "-m", "Initial"]);
    }

    fn folder_project(
        f: &Fixture,
        extras: &[(&str, bool)],
    ) -> (
        std::sync::Arc<std::sync::Mutex<crate::storage::Store>>,
        crate::storage::Project,
        crate::storage::Session,
    ) {
        let store = std::sync::Arc::new(std::sync::Mutex::new(
            crate::storage::Store::open(Path::new(":memory:")).unwrap(),
        ));
        let guard = store.lock().unwrap();
        let project = guard.add_project(&f.root).unwrap();
        for (name, repo) in extras {
            let path = f.base.join(name);
            if *repo {
                init_repo_at(&path, &format!("{name}.txt"));
            } else {
                fs::create_dir_all(&path).unwrap();
            }
            guard.add_project_folder(&project.id, &path).unwrap();
        }
        let session = guard
            .create_session(&project.id, "claude", "sonnet", "full")
            .unwrap();
        drop(guard);
        (store, project, session)
    }

    /// REGRESSION PIN (passes before the multi-repo worktree change): a
    /// single-folder project's worktree task records exactly today's state, one
    /// checkout in sessions.worktree_path and no per-repo rows at all.
    #[test]
    fn single_folder_worktree_creation_records_only_the_primary() {
        use crate::storage::Store;
        use std::sync::{Arc, Mutex};
        let f = Fixture::new(true);
        let store = Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&f.root).unwrap();
        let source = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "sonnet", "full")
            .unwrap();
        let task = crate::create_worktree_task(&store, &source.id, "solo".into()).unwrap();
        assert_eq!(
            PathBuf::from(task.worktree_path.clone().unwrap()),
            fs::canonicalize(f.base.join("project-worktrees/pandacode-solo")).unwrap()
        );
        {
            let store = store.lock().unwrap();
            let repos: i64 = store
                .db
                .query_row("SELECT COUNT(*) FROM session_repos", [], |r| r.get(0))
                .unwrap();
            assert_eq!(repos, 1, "a single-folder task records only the primary pin");
            let (path, worktree): (String, String) = store
                .db
                .query_row("SELECT path,worktree_path FROM session_repos", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(PathBuf::from(path), PathBuf::from(&project.path), "the pin names the primary folder");
            assert_eq!(
                PathBuf::from(worktree),
                fs::canonicalize(f.base.join("project-worktrees/pandacode-solo")).unwrap(),
                "the pin carries the task's worktree"
            );
            assert_eq!(store.workspace_folders(&project.id, &task.id).unwrap().len(), 1);
        }
    }

    /// REGRESSION PIN (passes before the multi-repo worktree change):
    /// workspace_root keeps meaning the primary repository's checkout even in a
    /// multi-folder project; additional folders never move it.
    #[test]
    fn workspace_root_stays_the_primary_checkout_in_multi_folder_projects() {
        use std::sync::{Arc, Mutex};
        let f = Fixture::new(true);
        let store = Arc::new(Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&f.root).unwrap();
        let docs = f.base.join("docs");
        fs::create_dir_all(&docs).unwrap();
        store.lock().unwrap().add_project_folder(&project.id, &docs).unwrap();
        let source = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "sonnet", "full")
            .unwrap();
        let task = crate::create_worktree_task(&store, &source.id, "primary-only".into()).unwrap();
        let worktree =
            fs::canonicalize(f.base.join("project-worktrees/pandacode-primary-only")).unwrap();
        let store = store.lock().unwrap();
        assert_eq!(store.workspace_root(&project.id, Some(&task.id)).unwrap(), worktree);
        assert_eq!(store.workspace_root(&project.id, Some(&source.id)).unwrap(), f.root);
        assert_eq!(store.workspace_root(&project.id, None).unwrap(), f.root);
    }

    /// The existing worktree entry points gain the per-repo loop without changing
    /// shape: the return stays a plain Session (the type annotation is the
    /// signature pin) and the additional repository gets its checkout in the store.
    #[test]
    fn the_existing_worktree_entry_point_creates_per_repo_worktrees_unchanged() {
        let f = Fixture::new(true);
        let (store, project, source) = folder_project(&f, &[("lib", true)]);
        let task: crate::storage::Session = crate::create_worktree_task_with_defaults(
            &store,
            &source.id,
            "entry".into(),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(task.worktree_path.is_some());
        let lib_entry = store
            .lock()
            .unwrap()
            .workspace_folders(&project.id, &task.id)
            .unwrap()[1]
            .clone();
        assert!(
            lib_entry
                .worktree
                .as_ref()
                .is_some_and(|wt| wt.ends_with("lib-worktrees/pandacode-entry")),
            "every entry point creates the per-repo checkouts, not just the new one: {lib_entry:?}"
        );
    }

    /// A worktree task in a multi-folder project carries one checkout per
    /// repository folder: the same branch name in each, each beside its own
    /// folder, the primary in sessions.worktree_path and the others per session
    /// repo. Plain folders are skipped: no checkout, no row, no outcome.
    #[test]
    fn multi_repo_worktree_tasks_create_one_worktree_per_repo_folder() {
        let f = Fixture::new(true);
        let (store, project, source) = folder_project(&f, &[("lib", true), ("docs", false)]);
        let (task, outcomes): (
            crate::storage::Session,
            Vec<crate::RepoWorktreeOutcome>,
        ) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let primary_worktree =
            fs::canonicalize(f.base.join("project-worktrees/pandacode-multi")).unwrap();
        let lib_worktree =
            fs::canonicalize(f.base.join("lib-worktrees/pandacode-multi")).unwrap();
        let docs = fs::canonicalize(f.base.join("docs")).unwrap();

        assert_eq!(
            PathBuf::from(task.worktree_path.clone().unwrap()),
            primary_worktree,
            "the primary worktree stays in sessions.worktree_path"
        );
        assert_eq!(task.worktree_branch.as_deref(), Some("pandacode/multi"));
        assert_eq!(outcomes.len(), 1, "only additional git repositories report outcomes");
        assert_eq!(outcomes[0].label, "lib");
        let created = outcomes[0].result.as_ref().expect("the lib checkout succeeds");
        assert_eq!(
            (created.path.as_path(), created.branch.as_str()),
            (lib_worktree.as_path(), "pandacode/multi"),
            "the same branch name in every repository"
        );

        assert_eq!(git_status(&primary_worktree, Trust::Desktop).unwrap().branch, "pandacode/multi");
        assert_eq!(git_status(&lib_worktree, Trust::Desktop).unwrap().branch, "pandacode/multi");
        assert_eq!(
            fs::read_to_string(lib_worktree.join("lib.txt")).unwrap(),
            "initial\n",
            "the checkout carries the repository's committed files"
        );
        assert!(!f.base.join("docs-worktrees").exists(), "plain folders get no worktree");

        {
            let store = store.lock().unwrap();
            assert_eq!(
                store.workspace_folders(&project.id, &task.id).unwrap(),
                vec![
                    RepoFolder {
                        path: primary_worktree.clone(),
                        label: "project".into(),
                        is_primary: true,
                        worktree: Some(primary_worktree.clone()),
                        branch: Some("pandacode/multi".into()),
                    },
                    RepoFolder {
                        path: lib_worktree.clone(),
                        label: "lib".into(),
                        is_primary: false,
                        worktree: Some(lib_worktree.clone()),
                        branch: Some("pandacode/multi".into()),
                    },
                    RepoFolder {
                        path: docs.clone(),
                        label: "docs".into(),
                        is_primary: false,
                        worktree: None,
                        branch: None,
                    },
                ]
            );
            let repos: i64 = store
                .db
                .query_row(
                    "SELECT COUNT(*) FROM session_repos WHERE session_id=?1",
                    [&task.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(repos, 2, "the primary pin plus the additional repository are recorded");
        }
        assert!(
            store
                .lock()
                .unwrap()
                .session(&source.id)
                .unwrap()
                .worktree_path
                .is_none(),
            "the source task itself is untouched, exactly as today"
        );
    }

    /// A repository whose checkout fails never aborts the task: the task exists
    /// with the primary and the repositories that succeeded, the failure rides
    /// the per-repo outcomes, and the failed repository records nothing.
    #[test]
    fn a_failing_repo_worktree_never_aborts_the_task_and_is_reported_per_repo() {
        let f = Fixture::new(true);
        let (store, project, source) =
            folder_project(&f, &[("lib", true), ("util", true), ("docs", false)]);
        // The lib worktree destination is already taken, so its checkout fails.
        fs::create_dir_all(f.base.join("lib-worktrees/pandacode-multi")).unwrap();
        let (task, outcomes): (
            crate::storage::Session,
            Vec<crate::RepoWorktreeOutcome>,
        ) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let util_worktree =
            fs::canonicalize(f.base.join("util-worktrees/pandacode-multi")).unwrap();
        let lib = fs::canonicalize(f.base.join("lib")).unwrap();

        assert!(
            task.worktree_path.is_some(),
            "the task is created with the primary worktree"
        );
        assert_eq!(
            outcomes.len(),
            2,
            "one outcome per additional git repository, in folder order"
        );
        assert_eq!(outcomes[0].label, "lib");
        let error = outcomes[0].result.as_ref().unwrap_err();
        assert!(
            error.contains("already exists") || error.contains("File exists"),
            "{error}"
        );
        assert_eq!(outcomes[1].label, "util");
        assert_eq!(outcomes[1].result.as_ref().unwrap().path, util_worktree);

        let folders = store
            .lock()
            .unwrap()
            .workspace_folders(&project.id, &task.id)
            .unwrap();
        assert_eq!(
            folders[1],
            RepoFolder {
                path: lib,
                label: "lib".into(),
                is_primary: false,
                worktree: None,
                branch: None,
            },
            "the failed repository keeps its main checkout and records nothing"
        );
        assert_eq!(folders[2].worktree.as_deref(), Some(util_worktree.as_path()));
    }

    /// The multi paths query lists every repository with its main checkout and
    /// this task's checkout; plain folders never appear; the primary is first.
    #[test]
    fn worktree_paths_all_lists_each_repository_with_its_main_and_worktree() {
        let f = Fixture::new(true);
        let (store, _project, source) = folder_project(&f, &[("lib", true), ("docs", false)]);
        let (task, _) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            crate::worktree_paths_all(&store, &task.id).unwrap(),
            vec![
                crate::RepoWorktreePaths {
                    label: "project".into(),
                    main: f.root.clone(),
                    worktree: Some(
                        fs::canonicalize(f.base.join("project-worktrees/pandacode-multi"))
                            .unwrap()
                    ),
                    branch: Some("pandacode/multi".into()),
                },
                crate::RepoWorktreePaths {
                    label: "lib".into(),
                    main: fs::canonicalize(f.base.join("lib")).unwrap(),
                    worktree: Some(
                        fs::canonicalize(f.base.join("lib-worktrees/pandacode-multi")).unwrap()
                    ),
                    branch: Some("pandacode/multi".into()),
                },
            ],
            "one entry per repository; plain folders are never listed"
        );
    }

    /// A repository whose checkout failed still lists, with no worktree, and the
    /// multi query keeps today's refusal for tasks without a worktree.
    #[test]
    fn worktree_paths_all_lists_repos_without_a_worktree_and_keeps_today_refusals() {
        let f = Fixture::new(true);
        let (store, _project, source) =
            folder_project(&f, &[("lib", true), ("util", true), ("docs", false)]);
        fs::create_dir_all(f.base.join("lib-worktrees/pandacode-multi")).unwrap();
        let (task, _) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let paths = crate::worktree_paths_all(&store, &task.id).unwrap();
        assert_eq!(paths.len(), 3, "the primary, the failed lib and util");
        assert_eq!(
            paths[1],
            crate::RepoWorktreePaths {
                label: "lib".into(),
                main: fs::canonicalize(f.base.join("lib")).unwrap(),
                worktree: None,
                branch: None,
            }
        );
        let error = crate::worktree_paths_all(&store, &source.id).unwrap_err();
        assert!(
            error.contains("main checkout"),
            "a task without a worktree keeps today's refusal: {error}"
        );
    }

    /// A single-folder task keeps exactly today's values in the multi query.
    #[test]
    fn worktree_paths_all_keeps_today_single_folder_values() {
        use crate::storage::Store;
        use std::sync::{Arc, Mutex};
        let f = Fixture::new(true);
        let store = Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&f.root).unwrap();
        let source = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "sonnet", "full")
            .unwrap();
        let task = crate::create_worktree_task(&store, &source.id, "solo".into()).unwrap();
        assert_eq!(
            crate::worktree_paths_all(&store, &task.id).unwrap(),
            vec![crate::RepoWorktreePaths {
                label: "project".into(),
                main: f.root.clone(),
                worktree: Some(PathBuf::from(task.worktree_path.clone().unwrap())),
                branch: task.worktree_branch.clone(),
            }],
            "single-folder tasks return exactly one entry with today's values"
        );
    }

    /// The folder qualifier resolves by label or effective path and defaults to
    /// the primary repository, whose effective path is the task's own checkout.
    #[test]
    fn git_repo_folder_qualifies_labels_and_paths_and_defaults_to_the_primary() {
        let f = Fixture::new(true);
        let (store, project, source) = folder_project(&f, &[("lib", true), ("docs", false)]);
        let (task, _) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let primary_worktree =
            fs::canonicalize(f.base.join("project-worktrees/pandacode-multi")).unwrap();
        let lib_worktree =
            fs::canonicalize(f.base.join("lib-worktrees/pandacode-multi")).unwrap();
        let lib = fs::canonicalize(f.base.join("lib")).unwrap();
        let docs = fs::canonicalize(f.base.join("docs")).unwrap();
        let resolve = |session: Option<&str>, qualifier: Option<&str>| {
            let store = store.lock().unwrap();
            crate::git_repo_folder(&store, &project.id, session, qualifier).unwrap()
        };

        let primary = resolve(Some(&task.id), None);
        assert!(primary.is_primary && primary.worktree.is_some());
        assert_eq!(
            primary.path, primary_worktree,
            "no qualifier keeps meaning the primary, worktree included"
        );
        assert_eq!(
            resolve(Some(&task.id), Some("project")).path,
            primary_worktree,
            "the primary answers to its label too"
        );
        assert_eq!(resolve(Some(&task.id), Some("lib")).path, lib_worktree);
        assert_eq!(
            resolve(Some(&task.id), Some(lib_worktree.to_str().unwrap())).path,
            lib_worktree,
            "the effective path qualifies"
        );
        assert_eq!(resolve(Some(&task.id), Some("docs")).path, docs);
        assert_eq!(resolve(Some(&task.id), Some(docs.to_str().unwrap())).path, docs);

        // A task without worktrees, and no session at all, resolve the plain folders.
        assert_eq!(resolve(Some(&source.id), None).path, f.root);
        assert_eq!(resolve(Some(&source.id), Some("lib")).path, lib);
        assert_eq!(resolve(None, None).path, f.root);
        assert_eq!(resolve(None, Some("lib")).path, lib);

        let error = {
            let store = store.lock().unwrap();
            crate::git_repo_folder(&store, &project.id, Some(&task.id), Some("nope"))
                .unwrap_err()
        };
        assert!(
            error.to_lowercase().contains("repositor") && error.contains("nope"),
            "an unknown qualifier names both the miss and the repositories: {error}"
        );
        let elsewhere = f.base.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let other = store.lock().unwrap().add_project(&elsewhere).unwrap();
        let error = {
            let store = store.lock().unwrap();
            crate::git_repo_folder(&store, &other.id, Some(&task.id), None).unwrap_err()
        };
        assert!(
            error.contains("does not belong"),
            "a foreign session keeps today's guard: {error}"
        );
    }

    /// The task_links key of a qualified repository: the primary keeps the legacy
    /// '' key whatever its own remote, an additional repository keys by its
    /// origin's `owner/name` read at its effective checkout (a task worktree
    /// included), and a folder without a GitHub identity has none. Unknown
    /// qualifiers keep git_repo_folder's refusal.
    #[test]
    fn task_link_repo_keys_each_qualified_repository_by_its_origin() {
        let f = Fixture::new(true);
        f.git(&["remote", "add", "origin", "https://github.com/o/primary.git"]);
        let (store, project, source) =
            folder_project(&f, &[("lib", true), ("web", true), ("plain", false)]);
        let lib = fs::canonicalize(f.base.join("lib")).unwrap();
        git_at(&lib, &["remote", "add", "origin", "https://github.com/o/lib.git"]);
        let web = fs::canonicalize(f.base.join("web")).unwrap();
        git_at(&web, &["remote", "add", "origin", "git@github.com:octo/web.git"]);
        let (task, _) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let key = |session: Option<&str>, qualifier: Option<&str>| {
            let store = store.lock().unwrap();
            crate::task_link_repo(&store, &project.id, session, qualifier).unwrap()
        };

        assert_eq!(
            key(Some(&source.id), None).as_deref(),
            Some(""),
            "the primary keys as the primary even with its own remote"
        );
        assert_eq!(
            key(Some(&task.id), None).as_deref(),
            Some(""),
            "the primary worktree keys as the primary"
        );
        assert_eq!(key(Some(&source.id), Some("lib")).as_deref(), Some("o/lib"));
        assert_eq!(
            key(Some(&task.id), Some("lib")).as_deref(),
            Some("o/lib"),
            "a task worktree of the lib repository shares its origin"
        );
        assert_eq!(key(Some(&source.id), Some("web")).as_deref(), Some("octo/web"));
        assert_eq!(
            key(Some(&source.id), Some("plain")),
            None,
            "a folder without a GitHub identity has no key"
        );
        assert_eq!(
            key(None, None).as_deref(),
            Some(""),
            "project-level reads default to the primary"
        );
        assert_eq!(
            key(None, Some("web")).as_deref(),
            Some("octo/web"),
            "project-level reads qualify the same way"
        );
        assert!(
            crate::task_link_repo(&store.lock().unwrap(), &project.id, Some(&source.id), Some("nope")).is_err(),
            "an unknown qualifier keeps git_repo_folder's refusal"
        );
    }

    /// Qualified Git operations run against the qualified repository's effective
    /// checkout: diff, stage, commit and push land in that repository's task
    /// branch, and no other checkout moves.
    #[test]
    fn qualified_git_operations_run_in_the_qualified_repositorys_checkout() {
        let f = Fixture::new(true);
        let (store, project, source) = folder_project(&f, &[("lib", true)]);
        let (task, _) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let lib = fs::canonicalize(f.base.join("lib")).unwrap();
        let lib_worktree =
            fs::canonicalize(f.base.join("lib-worktrees/pandacode-multi")).unwrap();
        let bare = f.base.join("lib-origin.git");
        git_at(&f.base, &["init", "--bare", "-b", "main", "lib-origin.git"]);
        git_at(&lib, &["remote", "add", "origin", bare.to_str().unwrap()]);

        let folder = {
            let store = store.lock().unwrap();
            crate::git_repo_folder(&store, &project.id, Some(&task.id), Some("lib")).unwrap()
        };
        assert_eq!(folder.path, lib_worktree);
        fs::write(folder.path.join("note.txt"), "qualified\n").unwrap();
        assert!(
            git_diff(&folder.path, Some("note.txt".into()), false, Trust::Desktop)
                .unwrap()
                .contains("+qualified")
        );
        assert!(
            git_diff(&lib, Some("note.txt".into()), false, Trust::Desktop)
                .unwrap()
                .is_empty(),
            "the repository's main checkout has no such change"
        );
        git_stage(&folder.path, vec!["note.txt".into()], true, Trust::Desktop).unwrap();
        git_commit(&folder.path, "Qualified commit".into(), Trust::Desktop).unwrap();
        assert!(git_status(&folder.path, Trust::Desktop).unwrap().files.is_empty());
        assert!(
            git_status(&lib, Trust::Desktop).unwrap().files.is_empty(),
            "the main checkout stays clean"
        );
        assert_eq!(
            git_status(&lib, Trust::Desktop).unwrap().branch,
            "main",
            "the repository's own branch never moved"
        );
        git_push(&folder.path, Trust::Desktop).unwrap();
        let shown = Command::new("git")
            .arg("-C")
            .arg(&lib)
            .args(["show", "pandacode/multi:note.txt"])
            .output()
            .unwrap();
        assert!(
            shown.status.success()
                && String::from_utf8_lossy(&shown.stdout) == "qualified\n",
            "the qualified commit lives on the repository's task branch"
        );
        let primary_worktree =
            fs::canonicalize(f.base.join("project-worktrees/pandacode-multi")).unwrap();
        assert_eq!(git_status(&primary_worktree, Trust::Desktop).unwrap().branch, "pandacode/multi");
        assert!(
            git_status(&primary_worktree, Trust::Desktop).unwrap().files.is_empty(),
            "the primary checkout is untouched"
        );
    }

    /// The branch-switch refusal follows the qualified repository: repositories
    /// with their own task checkout keep their branch, others still switch.
    #[test]
    fn branch_switch_refusal_follows_the_qualified_repository() {
        let f = Fixture::new(true);
        let (store, project, source) = folder_project(&f, &[("lib", true), ("util", true)]);
        fs::create_dir_all(f.base.join("lib-worktrees/pandacode-multi")).unwrap();
        let (task, _) = crate::create_worktree_task_with_repos(
            &store,
            &source.id,
            "multi".into(),
            None,
            false,
            false,
        )
        .unwrap();
        let lib = fs::canonicalize(f.base.join("lib")).unwrap();
        for qualifier in [None, Some("util")] {
            let error = {
                let store = store.lock().unwrap();
                crate::switch_branch_root(&store, &project.id, Some(&task.id), qualifier)
                    .unwrap_err()
            };
            assert!(
                error.contains("own worktree"),
                "today's refusal, per repository now: {error} for {qualifier:?}"
            );
        }
        assert_eq!(
            {
                let store = store.lock().unwrap();
                crate::switch_branch_root(&store, &project.id, Some(&task.id), Some("lib"))
                    .unwrap()
            },
            lib,
            "a repository without its own task checkout still switches"
        );
        assert_eq!(
            {
                let store = store.lock().unwrap();
                crate::switch_branch_root(&store, &project.id, Some(&source.id), None).unwrap()
            },
            f.root,
            "a task without any worktree switches its primary, exactly as today"
        );
    }

    /// The multi-repo status payload: one entry per folder in folder order, each
    /// read from its effective checkout (worktree included), ahead/behind its
    /// upstream when one exists, while the top level keeps carrying the primary
    /// repository exactly as today's single-repo payload.
    #[test]
    fn git_status_all_reports_one_entry_per_folder_with_the_primary_at_the_top_level() {
        let f = Fixture::new(true);
        // The primary tracks a remote: one local commit ahead, one remote commit behind.
        let origin = f.base.join("origin.git");
        git_at(&f.base, &["init", "--bare", "-b", "main", "origin.git"]);
        git_at(&f.root, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git_at(&f.root, &["push", "-u", "origin", "main"]);
        fs::write(f.root.join("ahead.txt"), "local\n").unwrap();
        git_at(&f.root, &["add", "ahead.txt"]);
        git_at(
            &f.root,
            &["-c", "core.hooksPath=/dev/null", "commit", "-m", "Ahead"],
        );
        let other = f.base.join("other");
        git_at(&f.base, &["clone", origin.to_str().unwrap(), "other"]);
        git_at(&other, &["config", "user.name", "Workspace Tests"]);
        git_at(&other, &["config", "user.email", "workspace@example.invalid"]);
        fs::write(other.join("behind.txt"), "remote\n").unwrap();
        git_at(&other, &["add", "behind.txt"]);
        git_at(
            &other,
            &["-c", "core.hooksPath=/dev/null", "commit", "-m", "Behind"],
        );
        git_at(&other, &["push", "origin", "main"]);
        git_at(&f.root, &["fetch", "origin"]);
        fs::write(f.root.join("dirty-a.txt"), "dirty\n").unwrap();

        // The lib repository reports through its task checkout, not its main one.
        let lib = f.base.join("lib");
        init_repo_at(&lib, "lib.txt");
        let lib_worktree = create_worktree_with(&lib, "docs-task", None, false)
            .unwrap()
            .path;
        fs::write(lib.join("main-note.txt"), "main side\n").unwrap();
        fs::write(lib_worktree.join("wt-note.txt"), "worktree side\n").unwrap();

        let docs = f.base.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("guide.md"), "plain\n").unwrap();

        let folders = vec![
            repo_folder(&f.root, "app", true),
            RepoFolder {
                path: lib_worktree.clone(),
                label: "lib".into(),
                is_primary: false,
                worktree: Some(lib_worktree.clone()),
                branch: Some("pandacode/docs-task".into()),
            },
            repo_folder(&docs, "docs", false),
        ];
        let status: super::GitStatusAll = git_status_per_folder(&folders, Trust::Desktop);
        let paths_of: fn(&super::RepoStatus) -> Vec<&str> = |repo: &super::RepoStatus| {
            repo.files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(status.repos.len(), 3, "one entry per folder, in order");
        assert_eq!(
            (status.branch.as_str(), status.is_repo),
            ("main", true),
            "the top level keeps the primary's numbers"
        );
        assert_eq!(
            (
                status.repos[0].label.as_str(),
                status.repos[0].branch.as_str(),
                status.repos[0].ahead,
                status.repos[0].behind
            ),
            ("app", "main", 1, 1)
        );
        assert_eq!(paths_of(&status.repos[0]), vec!["dirty-a.txt"]);
        assert_eq!(
            (
                status.repos[1].label.as_str(),
                status.repos[1].branch.as_str(),
                status.repos[1].ahead,
                status.repos[1].behind
            ),
            ("lib", "pandacode/docs-task", 0, 0)
        );
        assert_eq!(
            paths_of(&status.repos[1]),
            vec!["wt-note.txt"],
            "status reads the effective checkout, never the main one"
        );
        assert_eq!(
            (status.repos[2].label.as_str(), status.repos[2].branch.as_str()),
            ("docs", "")
        );
        assert!(status.repos[2].files.is_empty(), "plain folders report nothing");
        assert_eq!(
            status
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            vec!["dirty-a.txt"],
            "the top-level files mirror the primary entry"
        );
    }

    /// Single-folder tasks report exactly one repo entry that mirrors the
    /// top-level payload, repo or not.
    #[test]
    fn git_status_all_keeps_single_folder_tasks_at_exactly_one_entry() {
        let f = Fixture::new(true);
        fs::write(f.root.join("note.txt"), "note\n").unwrap();
        let status = git_status_per_folder(&[repo_folder(&f.root, "app", true)], Trust::Desktop);
        assert_eq!(status.repos.len(), 1);
        assert_eq!(status.repos[0].label, "app");
        assert_eq!(status.repos[0].branch, status.branch);
        assert_eq!(status.repos[0].files.len(), status.files.len());
        assert!(status.is_repo);

        let docs = f.base.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let plain = git_status_per_folder(&[repo_folder(&docs, "docs", true)], Trust::Desktop);
        assert!(!plain.is_repo, "a plain folder reports not-a-repo as today");
        assert_eq!(plain.repos.len(), 1);
        assert_eq!(plain.repos[0].branch, "");
        assert!(plain.repos[0].files.is_empty());
    }
}
