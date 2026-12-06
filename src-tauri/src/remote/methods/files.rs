//! PandaConnect methods for the `files` feature group: the computer's projects, a file browser
//! over a project's (or a task's) checkout, and `files.write` (Full) to save one text file. See `methods/mod.rs`
//! and docs/remote-access.md, "Adding a method".
//!
//! Paths go through `path_param` (relative, no `..`, no `.git`). Text and image reads check
//! the opened file under a pinned checkout. Listings and search share the desktop's
//! workspace helpers and filter their results for Connect.
//!
//! `files.read` text pages carry the whole file's `hash`; `files.write` saves only when its
//! `baseHash` still matches the file on disk, else it answers [`WRITE_CONFLICT`].
use super::{id_param, path_param, Access, Ctx, Method, Reply, Run, PAGE_BUDGET};
use crate::{AppState, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex as StdMutex, Weak};

/// Projects one `projects.list` returns; the desktop sidebar is far smaller in practice.
const MAX_PROJECTS: usize = 300;
/// Text bytes one `files.read` page carries before JSON escaping.
const READ_CHUNK: usize = 96 * 1024;
/// Base64 characters one `files.image` (and progress media) page carries; a multiple of 4.
pub(crate) const DATA_CHUNK: usize = 160 * 1024;
/// Filename hits one `files.search` returns.
const MAX_SEARCH: usize = 200;
/// Files and lines one `files.grep` returns.
const MAX_GREP_FILES: usize = 100;
const MAX_GREP_LINES: usize = 500;
/// The desktop's search limit for queries.
const MAX_QUERY: usize = 512;
const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "svg"];
/// Files that commonly hold credentials, as lowercase name patterns (`*` matches any run of
/// characters). Below Full access a phone may see their names in `files.list` but cannot
/// read them, and `files.search`/`files.grep` leave them out.
const SECRET_FILES: &[&str] = &[
    ".env", ".env.*", ".envrc", ".dev.vars", "*.pem", "*.key", "id_rsa*", "id_ed25519*", "id_ecdsa*", "id_dsa*", ".npmrc", ".netrc", ".pypirc", "credentials", "credentials*.json", ".git-credentials", ".pgpass",
    "*.tfvars", "terraform.tfstate*", ".htpasswd", "*.p12", "*.pfx", "*.keystore", "*.jks", "kubeconfig", ".yarnrc.yml",
    "application_default_credentials.json", "*-credentials.json", "service-account*.json", "service_account*.json",
    ".vault-token", ".s3cfg", ".boto", "auth.json", "*.ovpn",
    // Round 11: MCP server configs carry tokens in `env`/headers; secrets files by convention.
    ".mcp.json", "secrets.*",
    // Round 12: env files named for their stage, and Firebase/GCP service-account keys.
    "*.env", "serviceaccountkey.json", "firebase-adminsdk*.json", "*-service-account*.json",
    // Round 16: PandaConnect's own secrets and grants, dot-credentials, signing and PuTTY keys,
    // GPG files and tool login configs.
    "connect-secrets.json", "connect-grants.json", ".credentials.json", "credentials.toml", "*.p8", "*.ppk", "*.gpg", ".terraformrc",
    // Round 17: Claude Code's user config (MCP servers with tokens) and shell/REPL histories,
    // which keep pasted tokens and `export KEY=...` lines.
    ".claude.json", ".zsh_history", ".bash_history", ".python_history",
    // Round 20: Gradle/Yarn/pip/rclone tokens, KeePass databases and the legacy Docker login.
    "gradle.properties", ".yarnrc", "pip.conf", "rclone.conf", "*.kdbx", ".dockercfg",
    // Round 22: more shell/REPL/database client histories and the ngrok agent config (authtoken).
    "fish_history", ".psql_history", ".mysql_history", ".node_repl_history", ".sqlite_history", ".irb_history", "ngrok.yml",
];
/// Files that hold credentials only in a known folder, as lowercase path endings
/// (`folder/name`, or more folders). Round 17: MCP server configs under each editor's or
/// agent's own name.
const SECRET_PATHS: &[&str] = &[
    ".kube/config", ".docker/config.json", "gh/hosts.yml", ".aws/config", ".claude/settings.local.json",
    ".cursor/mcp.json", ".vscode/mcp.json", ".roo/mcp.json", ".gemini/settings.json", ".codex/config.toml",
    // Round 20: Maven's server passwords and the `hub` CLI's GitHub token.
    ".m2/settings.xml", ".config/hub",
    // Round 21: Gemini and Qwen CLI logins, Azure's token cache, GitHub Copilot's app tokens,
    // and the Netlify and Cloudflare Wrangler CLI logins.
    ".gemini/oauth_creds.json", ".qwen/oauth_creds.json", ".azure/msal_token_cache.json", "github-copilot/apps.json", ".netlify/config.json",
    ".wrangler/config/default.toml",
    // Round 22: Hugging Face, GitHub Copilot, Firebase, Stripe and Fly.io CLI logins.
    ".huggingface/token", "huggingface/token", ".config/github-copilot/hosts.json", "configstore/firebase-tools.json", ".config/stripe/config.toml",
    ".fly/config.yml",
];
/// Round 21: a file name that is a secret anywhere below a folder sequence: gcloud's legacy
/// per-account credentials (`gcloud/legacy_credentials/<account>/adc.json`).
const SECRET_BELOW: &[(&[&str], &str)] = &[(&["gcloud", "legacy_credentials"], "adc.json")];
/// Folders whose every file is treated as a secret, wherever they sit in the path.
const SECRET_FOLDERS: &[&str] = &[".ssh", ".gnupg"];
/// A Full-scope method: a grant check against it tells whether the calling device has Full.
const FULL_PROBE: &str = "terminal.open";
/// Largest text `files.write` saves: a request frame is 256 KiB sealed, and escaping can double text.
pub(crate) const WRITE_LIMIT: usize = 64 * 1024;
/// The distinct error a stale `files.write` gets; the phone matches its start.
pub(crate) const WRITE_CONFLICT: &str = "Changed on the computer since you opened it.";
/// Why a write into a checkout with a running agent is refused.
const WRITE_RUNNING: &str = "An agent is working in this checkout. Wait for it to finish, then save.";
/// Why a secret file is refused.
pub(crate) const SECRET_REFUSED: &str = "This file may hold secrets. Give this phone Full access on the computer to open it.";
/// Round 22: why a project rooted at `/`, the home folder or one of its ancestors is refused to
/// a device below Full (its files would be the whole home folder: keys, configs, histories).
pub(crate) const HOME_ROOT_REFUSED: &str = "This project is your home folder; open files from it on this computer.";
/// Round 23: why a project that is, holds or sits inside PandaCode's app data folder (the
/// database, secrets file, attachments) is refused below Full.
pub(crate) const APP_DATA_ROOT_REFUSED: &str = "This project holds PandaCode's own data; open files from it on this computer.";
/// Why a hard-linked file is refused: its other name may be anywhere (`~/.ssh/id_rsa`), out of
/// reach of the secret-name and symlink checks.
pub(crate) const HARD_LINK_REFUSED: &str = crate::workspace::HARD_LINK_REFUSED;

/// Where a call reads: a registered project's main checkout, or a task's own checkout.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Project(String),
    Task(String),
}

/// `sessionId` (a task's checkout) wins over `projectId`; one of them is required.
pub(crate) fn target_param(params: &Value) -> Result<Target> {
    if params.get("sessionId").is_some_and(|v| !v.is_null()) {
        return Ok(Target::Task(id_param(params, "sessionId")?));
    }
    if params.get("projectId").is_some_and(|v| !v.is_null()) {
        return Ok(Target::Project(id_param(params, "projectId")?));
    }
    Err("Choose a project or a task.".into())
}

/// The target's project id and checkout. Bot workspaces and mirrored tasks are refused.
pub(crate) async fn resolve(state: &AppState, target: &Target) -> Result<(String, PathBuf)> {
    let (store, target) = (state.store.clone(), target.clone());
    crate::blocking(move || resolve_from(&*store.lock().map_err(|e| e.to_string())?, &target)).await
}

pub(super) fn resolve_from(store: &crate::storage::Store, target: &Target) -> Result<(String, PathBuf)> {
    let (project_id, session_id, bot_error) = match target {
        Target::Task(id) => {
            let task = super::super::host::task_reads::checkout(store, id)?;
            (task.project_id, Some(id.as_str()), super::super::host::BOT_WORKSPACE_REFUSED)
        }
        Target::Project(id) => (id.clone(), None, "That project belongs to a bot."),
    };
    if crate::bots::project_ids(store)?.contains(&project_id) {
        return Err(bot_error.into());
    }
    let root = store.workspace_root(&project_id, session_id)?;
    Ok((project_id, root))
}

/// A search query: 1 to 512 bytes, no NUL (the desktop's own bounds).
pub(crate) fn query_param(params: &Value) -> Result<String> {
    let query = params.get("query").and_then(Value::as_str).unwrap_or_default();
    if query.trim().is_empty() || query.len() > MAX_QUERY || query.contains('\0') {
        return Err("Search for 1 to 512 characters.".into());
    }
    Ok(query.to_owned())
}

pub(crate) fn offset_param(params: &Value) -> Result<usize> {
    match params.get("offset").filter(|v| !v.is_null()) {
        None => Ok(0),
        Some(value) => value.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| "Invalid offset.".into()),
    }
}

fn flag_param(params: &Value, key: &str) -> Result<bool> {
    match params.get(key).filter(|v| !v.is_null()) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| format!("Invalid {key}.")),
    }
}

/// A `data:<mime>;base64,<data>` URL split into its parts.
pub(crate) fn split_data_url(url: &str) -> Result<(&str, &str)> {
    let rest = url.strip_prefix("data:").ok_or("Invalid image.")?;
    let (mime, data) = rest.split_once(";base64,").ok_or("Invalid image.")?;
    Ok((mime, data))
}

/// One page of a base64 payload: `{mime, total, offset, data, done}`.
pub(crate) fn data_page(mime: &str, data: &str, offset: usize) -> Result<Value> {
    if offset > data.len() || !offset.is_multiple_of(4) {
        return Err("Invalid offset.".into());
    }
    let end = (offset + DATA_CHUNK).min(data.len());
    Ok(json!({"mime": mime, "total": data.len(), "offset": offset, "data": &data[offset..end], "done": end == data.len()}))
}

/// One page of text from `offset` (bytes): ends on a line break when one is near, never mid-character,
/// and shrinks until its JSON fits [`PAGE_BUDGET`].
pub(crate) fn text_page(text: &str, offset: usize, chunk: usize) -> Result<Value> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return Err("Invalid offset.".into());
    }
    let mut size = chunk.max(1024);
    loop {
        let mut end = (offset + size).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end < text.len() {
            if let Some(newline) = text[offset..end].rfind('\n').filter(|at| *at > 0) {
                end = offset + newline + 1;
            }
        }
        let page = json!({"kind": "text", "text": &text[offset..end], "offset": offset, "total": text.len(), "done": end == text.len()});
        if page.to_string().len() <= PAGE_BUDGET || size <= 1024 {
            return Ok(page);
        }
        size /= 2;
    }
}

/// What `files.read` says instead of text for a file it cannot show as text.
fn unreadable(path: &str, error: &str) -> Option<Value> {
    let kind = if error.starts_with("Binary files") || error.starts_with("File is not UTF-8") {
        "binary"
    } else if error.starts_with("File exceeds") {
        "tooLarge"
    } else {
        return None;
    };
    Some(json!({"kind": kind, "path": path, "message": error}))
}

fn is_image(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Whether `pattern` (lowercase, `*` for any run of characters) matches all of `name`.
fn glob_match(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for part in middle {
        let Some(at) = rest.find(part) else { return false };
        rest = &rest[at + part.len()..];
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// Whether a file name is one of the [`SECRET_FILES`].
pub(crate) fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_FILES.iter().any(|pattern| glob_match(pattern, &name))
}

/// Whether a path names a secret file: by its name ([`SECRET_FILES`]), by its folder and
/// name ([`SECRET_PATHS`]), or by lying under a [`SECRET_FOLDERS`] folder.
pub(crate) fn is_secret_path(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str());
    if name.is_some_and(is_secret_name) {
        return true;
    }
    let under_secret_folder = path
        .parent()
        .is_some_and(|parent| parent.components().any(|part| part.as_os_str().to_str().is_some_and(|part| SECRET_FOLDERS.iter().any(|folder| part.eq_ignore_ascii_case(folder)))));
    if under_secret_folder {
        return true;
    }
    let parts: Vec<String> = path.components().filter_map(|part| part.as_os_str().to_str()).map(str::to_ascii_lowercase).collect();
    let joined = parts.join("/");
    let tail_matches = |pattern: &str| joined == pattern || joined.strip_suffix(pattern).is_some_and(|head| head.ends_with('/'));
    if SECRET_PATHS.iter().any(|pattern| tail_matches(pattern)) {
        return true;
    }
    let Some((name, folders)) = parts.split_last() else { return false };
    SECRET_BELOW.iter().any(|(below, file)| name == file && folders.windows(below.len()).any(|window| window.iter().zip(below.iter()).all(|(part, want)| part == want)))
}

/// Whether `path` under `root` names a secret file, or is a symlink that resolves to one.
fn is_secret(root: &Path, path: &str) -> bool {
    is_secret_path(Path::new(path)) || root.join(path).canonicalize().is_ok_and(|resolved| is_secret_path(&resolved))
}

/// Whether `root` is the file system root, `home`, or a folder that contains `home`. Both are
/// compared as given and canonicalized, so a symlinked or `..`-spelled root is caught too.
pub(crate) fn exposes_home(root: &Path, home: Option<&Path>) -> bool {
    let roots = path_forms(root);
    if roots.iter().any(|root| root.parent().is_none()) {
        return true;
    }
    let Some(home) = home.filter(|home| !home.as_os_str().is_empty()) else { return false };
    let homes = path_forms(home);
    roots.iter().any(|root| homes.iter().any(|home| home.starts_with(root)))
        || {
            #[cfg(target_os = "linux")]
            {
                let (root, home) = (roots.last().unwrap(), homes.last().unwrap());
                directory_in_ancestors(root, home, true, pin_directory)
                    || directory_in_ancestors(home, root, false, pin_directory)
            }
            #[cfg(not(target_os = "linux"))]
            false
        }
}

/// A path as given and, when it resolves, canonicalized (symlinks, `..`).
fn path_forms(path: &Path) -> Vec<PathBuf> {
    let mut forms = vec![path.to_path_buf()];
    if let Ok(resolved) = path.canonicalize() {
        forms.push(resolved);
    }
    forms
}

/// Round 23: whether `root` is, contains or sits inside the app data folder `data`
/// (`secret_store::dir()`, set at startup from Tauri's `app_data_dir`), in either spelling.
pub(crate) fn touches_app_data(root: &Path, data: Option<&Path>) -> bool {
    let Some(data) = data.filter(|data| !data.as_os_str().is_empty()) else { return false };
    let roots = path_forms(root);
    let datas = path_forms(data);
    roots.iter().any(|root| datas.iter().any(|data| data.starts_with(root) || root.starts_with(data)))
        || {
            #[cfg(target_os = "linux")]
            {
                let (root, data) = (roots.last().unwrap(), datas.last().unwrap());
                directory_in_ancestors(root, data, true, pin_directory)
                    || directory_in_ancestors(data, root, true, pin_directory)
            }
            #[cfg(not(target_os = "linux"))]
            false
        }
}

#[cfg(any(target_os = "linux", all(unix, test)))]
fn pin_directory(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    #[cfg(target_os = "linux")]
    let flags = flags | libc::O_PATH;
    std::fs::File::options().read(true).custom_flags(flags).open(path).ok()
}

/// Compares opened directory identities. A bind mount keeps the source directory's device
/// and inode even when canonicalization leaves its mount path unchanged.
#[cfg(any(target_os = "linux", all(unix, test)))]
fn directory_in_ancestors(
    protected: &Path,
    candidate: &Path,
    include_named: bool,
    pin: impl Fn(&Path) -> Option<std::fs::File>,
) -> bool {
    let Some(protected_handle) = pin(protected) else { return false };
    let Ok(identity) = protected_handle.metadata() else { return false };
    candidate.ancestors().any(|ancestor| {
        // Ordinary projects inside home are allowed. An ancestor with a different path
        // and home's identity is an alias, even if the alias also sits inside home.
        (include_named || ancestor != protected)
            && pin(ancestor).and_then(|handle| handle.metadata().ok())
                .is_some_and(|metadata| crate::tool_images::same_directory_identity(&identity, &metadata))
    })
}

/// Applies the root identity rule to pinned directories opened below the checkout as well.
fn with_file_root_protection<T>(full: bool, action: impl FnOnce() -> T) -> T {
    #[cfg(target_os = "linux")]
    if !full {
        return with_file_root_identities(home_dir().as_deref(), crate::secret_store::dir(), action);
    }
    let _ = full;
    action()
}

#[cfg(any(target_os = "linux", all(unix, test)))]
fn with_file_root_identities<T>(
    home: Option<&Path>,
    data: Option<&Path>,
    action: impl FnOnce() -> T,
) -> T {
    use crate::tool_images::ProtectedDirectory;

    let home = home.filter(|path| !path.as_os_str().is_empty());
    let data = data.filter(|path| !path.as_os_str().is_empty());
    let attachments = data.map(|path| path.join("attachments"));
    let directories = [
        (home, true, HOME_ROOT_REFUSED),
        (data, false, APP_DATA_ROOT_REFUSED),
        (attachments.as_deref(), false, APP_DATA_ROOT_REFUSED),
    ]
    .into_iter()
    .filter_map(|(path, home, refusal)| {
        let path = path?.canonicalize().ok()?;
        let identity = pin_directory(&path)?.metadata().ok()?;
        Some(ProtectedDirectory { identity, allowed_ancestor: home.then_some(path), refusal })
    })
    .collect();
    crate::tool_images::with_protected_directories(directories, action)
}

/// The filename APIs use the desktop's pathname-based index and listing. Check the requested
/// folder and each returned name as well, including names from a cached search index.
fn allow_file_name(root: &Path, path: &str, full: bool) -> Result<()> {
    #[cfg(any(target_os = "linux", all(unix, test)))]
    if !full {
        let (Ok(root), Ok(target)) = (root.canonicalize(), root.join(path).canonicalize()) else {
            return Ok(());
        };
        for ancestor in target.ancestors().take_while(|p| p.starts_with(&root)) {
            if let Some(directory) = pin_directory(ancestor) {
                crate::tool_images::check_protected_directory(&directory, None)
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    let _ = (root, path, full);
    Ok(())
}

fn home_dir_from_env(
    windows: bool,
    home: Option<std::ffi::OsString>,
    userprofile: Option<std::ffi::OsString>,
    homedrive: Option<std::ffi::OsString>,
    homepath: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let non_empty = |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty());
    if windows {
        if let Some(profile) = non_empty(userprofile) {
            return Some(PathBuf::from(profile));
        }
        if let (Some(mut drive), Some(path)) = (non_empty(homedrive), non_empty(homepath)) {
            drive.push(path);
            return Some(PathBuf::from(drive));
        }
    }
    non_empty(home).map(PathBuf::from)
}

/// The user's home folder (`USERPROFILE` or `HOMEDRIVE`+`HOMEPATH` on Windows, `HOME` fallback).
fn home_dir() -> Option<PathBuf> {
    home_dir_from_env(
        cfg!(windows),
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
        std::env::var_os("HOMEDRIVE"),
        std::env::var_os("HOMEPATH"),
    )
}

#[cfg(test)]
fn allow_root_with_home(root: &Path, home: Option<&Path>, full: bool) -> Result<()> {
    if !full && exposes_home(root, home) {
        return Err(HOME_ROOT_REFUSED.into());
    }
    if !full && touches_app_data(root, crate::secret_store::dir()) {
        return Err(APP_DATA_ROOT_REFUSED.into());
    }
    Ok(())
}

/// Round 22: refuses a checkout that [`exposes_home`] to a device below Full, for `files.*`,
/// `task.diff`, `turn.diff` and `task.workspaceImage`. Touches the file system (canonicalize),
/// so callers run it inside `blocking`.
pub(crate) fn allow_root(root: &Path, full: bool) -> Result<()> {
    if !full && exposes_home(root, home_dir().as_deref()) {
        return Err(HOME_ROOT_REFUSED.into());
    }
    if !full && touches_app_data(root, crate::secret_store::dir()) {
        return Err(APP_DATA_ROOT_REFUSED.into());
    }
    Ok(())
}

/// Whether the calling device has Full scope (Ctx carries only the host's setting).
pub(crate) fn device_has_full(ctx: &Ctx<'_>) -> bool {
    device_from_has_full(ctx.app, ctx.from)
}

/// `device_has_full` for callers outside the method table (`host.rs`), which hold `app` and `from`.
pub(crate) fn device_from_has_full(app: &tauri::AppHandle, from: &str) -> bool {
    super::super::grants::check(app, from, FULL_PROBE).is_ok()
}

/// Keeps the first `max_lines` matching lines across at most `max_files` files of a
/// serialized `TextSearchResult` (`{files: [{path, matches}], truncated}`).
fn bound_grep(result: Value, max_files: usize, max_lines: usize) -> Value {
    let mut truncated = result["truncated"].as_bool().unwrap_or(false);
    let mut lines = 0;
    let mut files = Vec::new();
    for file in result["files"].as_array().map(Vec::as_slice).unwrap_or_default() {
        if files.len() >= max_files || lines >= max_lines {
            truncated = true;
            break;
        }
        let matches = file["matches"].as_array().map(Vec::as_slice).unwrap_or_default();
        let keep = matches.len().min(max_lines - lines);
        truncated |= keep < matches.len();
        lines += keep;
        files.push(json!({"path": file["path"], "matches": &matches[..keep]}));
    }
    while json!({"files": files}).to_string().len() > PAGE_BUDGET - 1024 && !files.is_empty() {
        files.pop();
        truncated = true;
    }
    json!({"files": files, "truncated": truncated})
}

fn display_path_with_home(path: &str, home: Option<&Path>) -> String {
    let home = home
        .and_then(|h| h.to_str())
        .map(|h| h.trim_end_matches(['/', '\\']))
        .filter(|h| !h.is_empty());
    match home.and_then(|home| path.strip_prefix(home)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') => {
            format!("~{rest}")
        }
        _ => Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// A project's path as the phone shows it: `~/…` below the home folder, else only the folder's
/// name (Round 20), so a checkout elsewhere (`/Volumes/<name>/…`) names no local path.
fn display_path(path: &str) -> String {
    display_path_with_home(path, home_dir().as_deref())
}

// ---- projects.list ----

#[derive(Debug)]
struct Projects;

impl Run for Projects {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let store = ctx.state().store.clone();
            crate::blocking(move || projects_list(&store)).await
        })
    }
}

pub(in crate::remote) fn project_display_name(project: &crate::storage::Project) -> &str {
    project.display_name.as_deref().filter(|name| !name.trim().is_empty()).unwrap_or(&project.name)
}

fn projects_list(store: &StdMutex<crate::storage::Store>) -> Result<Value> {
    let (rows, bots) = {
        let store = store.lock().map_err(|e| e.to_string())?;
        (store.projects()?, crate::bots::project_ids(&store)?.into_iter().collect::<HashSet<_>>())
    };
    let projects: Vec<Value> = rows
        .into_iter()
        .filter(|project| !bots.contains(&project.id))
        .take(MAX_PROJECTS)
        .map(|project| {
            let root = Path::new(&project.path);
            let display_name = project_display_name(&project);
            json!({
                "id": project.id,
                "name": display_name,
                "displayName": display_name,
                "path": display_path(&project.path),
                "repo": crate::github_hub::project_repo(root),
                "chat": crate::chats::is_chat_folder(root),
                "addedOrder": project.added_order,
            })
        })
        .collect();
    Ok(json!({"projects": projects}))
}

// ---- files.list ----

#[derive(Debug, PartialEq)]
struct List {
    target: Target,
    path: Option<String>,
}

impl Run for List {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (_, root) = resolve(&ctx.state(), &self.target).await?;
            let full = device_has_full(&ctx);
            let path = self.path;
            crate::blocking(move || {
                allow_root(&root, full)?;
                with_file_root_protection(full, || {
                    if let Some(path) = &path {
                        outside_git(&root, path)?;
                    }
                    allow_file_name(&root, path.as_deref().unwrap_or(""), full)?;
                    let entries = crate::workspace::list_files(&root, path.clone())?;
                    let truncated = entries.len() >= 500;
                    let entries: Vec<Value> = entries.into_iter()
                        .filter(|e| !into_git(&root, &e.path) && allow_file_name(&root, &e.path, full).is_ok())
                        .map(|e| json!({"name": e.name, "path": e.path, "dir": e.is_dir})).collect();
                    Ok(json!({"path": path.unwrap_or_default(), "entries": entries, "truncated": truncated}))
                })
            })
            .await
        })
    }
}

// ---- files.read ----

#[derive(Debug, PartialEq)]
struct Read {
    target: Target,
    path: String,
    offset: usize,
}

impl Run for Read {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (_, root) = resolve(&ctx.state(), &self.target).await?;
            let full = device_has_full(&ctx);
            let (path, offset) = (self.path, self.offset);
            crate::blocking(move || {
                allow_root(&root, full)?;
                if is_image(&path) {
                    open_checked(&root, &path, full, IMAGE_UNAVAILABLE)?;
                    return Ok(json!({"kind": "image", "path": path}));
                }
                read_page(&root, path, offset, full)
            })
            .await
        })
    }
}

fn read_page(root: &Path, path: String, offset: usize, full: bool) -> Result<Value> {
    match read_text_checked(root, &path, full) {
        Ok(text) => {
            let mut page = text_page(&text, offset, READ_CHUNK)?;
            page["path"] = json!(path);
            page["hash"] = json!(content_hash(&text));
            Ok(page)
        }
        Err(error) => unreadable(&path, &error).ok_or(error),
    }
}

// ---- files.image ----

#[derive(Debug, PartialEq)]
struct Image {
    target: Target,
    path: String,
    offset: usize,
}

impl Run for Image {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (_, root) = resolve(&ctx.state(), &self.target).await?;
            let full = device_has_full(&ctx);
            let (path, offset) = (self.path, self.offset);
            crate::blocking(move || {
                let url = checked_image_data_url(&root, &path, full)?;
                let (mime, data) = split_data_url(&url)?;
                data_page(mime, data, offset)
            })
            .await
        })
    }
}

/// The one way PandaConnect reads a workspace image (`files.image`, `task.workspaceImage`):
/// refuses a path that resolves into `.git`, a secret file (or a symlink to one) to a device
/// below Full, and a hard-linked file to every device, before reading. The `full` variant hands
/// back the raw bytes, so a `logo.png -> .env` symlink must never get this far.
pub(crate) fn checked_image_data_url(root: &Path, path: &str, device_has_full: bool) -> Result<String> {
    allow_root(root, device_has_full)?;
    image_data_url_checked(root, path, device_has_full)
}

// ---- handle-checked reads ----

/// Same limits and messages as the desktop's `workspace::read_file` and `image_data_url`.
const TEXT_LIMIT: u64 = 128 * 1024;
const TEXT_NOT_REGULAR: &str = "Only regular text files can be previewed";
const TEXT_TOO_LARGE: &str = "File exceeds the 128 KiB preview limit";
const IMAGE_LIMIT: u64 = 8 * 1024 * 1024;
const IMAGE_UNAVAILABLE: &str = "The image is missing or larger than 8 MB";
/// Why a read is refused when the file changed between the checks and the open.
const FILE_CHANGED: &str = "This file changed while it was being opened. Try again.";
/// Why a write to a symbolic link is refused (matches desktop explorer and Windows writes).
#[cfg(unix)]
const SYMLINK_WRITE_REFUSED: &str = "Symbolic links cannot be edited.";

/// Round 16+: opens `path` under `root` once for a remote read and checks the handle, so the
/// file cannot be swapped (for a symlink, a hard link or another file) between the path checks
/// and the read.
///
/// On Unix, traverses every directory component from a pinned checkout directory FD via
/// `open_directory_at` (`O_NOFOLLOW | O_DIRECTORY`, plus `require_local_directory` unless the
/// caller widened the [`crate::tool_images::MountPolicy`]: reads accept network mounts, writes
/// do not), rejecting intermediate symlinks without calling `canonicalize()`, and opens the
/// final component via `openat(..., O_NOFOLLOW | O_NONBLOCK)` (reads resolve final-component
/// in-project symlinks in-memory via `readlinkat` and re-walk from the pinned root FD; writes
/// pass `follow_leaf_symlink = false` and refuse final-component symlinks on `ELOOP`).
///
/// On Windows, pins the checkout via `open_checkout_dir`, opens with
/// `FILE_FLAG_OPEN_REPARSE_POINT` (rejecting `FILE_ATTRIBUTE_REPARSE_POINT`), checks
/// `nNumberOfLinks` and file identity (`dwVolumeSerialNumber`, `nFileIndexHigh`, `nFileIndexLow`)
/// via `GetFileInformationByHandle`, and verifies `GetFinalPathNameByHandleW` stays inside the
/// pinned checkout.
#[cfg(unix)]
fn open_checked(
    root: &Path,
    path: &str,
    full: bool,
    not_regular: &str,
) -> Result<(PathBuf, std::fs::File)> {
    // Reads confine like Design but accept network and FUSE mounts; writes keep the local rule.
    let pinned = with_file_root_protection(full, || {
        crate::checkout::with_any_mount(|| open_pinned_unix(root, path, full, not_regular, true))
    })?;
    Ok((pinned.resolved, pinned.file))
}

#[cfg(unix)]
struct PinnedFile {
    resolved: PathBuf,
    file: std::fs::File,
    parent: std::fs::File,
    parent_parts: Vec<std::ffi::OsString>,
    root_identity: crate::checkout::CheckoutIdentity,
    file_name: std::ffi::CString,
}

#[cfg(unix)]
fn open_pinned_unix(
    root: &Path,
    path: &str,
    full: bool,
    not_regular: &str,
    follow_leaf_symlink: bool,
) -> Result<PinnedFile> {
    use std::ffi::{CString, OsString};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    const MAX_SYMLINK_HOPS: usize = 16;

    let checkout = crate::checkout::open_checkout_dir(root)?;
    let base = checkout.canonical_path();
    let root_fd = checkout.child_cwd_fd();

    let mut current_parts = parse_relative_parts(Path::new(path))?;
    if !full && is_secret_path(Path::new(path)) {
        return Err(SECRET_REFUSED.into());
    }

    let mut hops = 0usize;
    loop {
        if current_parts.is_empty() {
            return Err(not_regular.into());
        }
        if has_git_component(&current_parts) {
            return Err("That file is not available.".into());
        }
        let rel_path: PathBuf = current_parts.iter().collect();
        if !full && is_secret_path(&base.join(&rel_path)) {
            return Err(SECRET_REFUSED.into());
        }

        let mut parent_dir: Option<std::fs::File> = None;
        let dir_count = current_parts.len() - 1;
        for (idx, part) in current_parts[..dir_count].iter().enumerate() {
            let c_name =
                CString::new(part.as_bytes()).map_err(|_| "That file is not available.")?;
            let dir_fd = parent_dir
                .as_ref()
                .map_or(root_fd.as_raw_fd(), |f| f.as_raw_fd());
            let policy = crate::tool_images::mount_policy();
            match crate::tool_images::open_directory_at(dir_fd, &c_name, policy) {
                Ok(fd) => parent_dir = Some(std::fs::File::from(fd)),
                Err(err) => {
                    if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
                        && is_symlink_at(dir_fd, &c_name)
                    {
                        let escapes = readlink_at(dir_fd, &c_name).ok().is_none_or(|target| {
                            resolve_symlink_parts(base, &current_parts[..idx], &target).is_err()
                        });
                        return Err(if escapes {
                            "Symlink points outside the project".into()
                        } else {
                            "Symlinked folders cannot be opened.".into()
                        });
                    }
                    return Err(err.to_string());
                }
            }
        }

        let last: &OsString = &current_parts[dir_count];
        let c_name = CString::new(last.as_bytes()).map_err(|_| "That file is not available.")?;
        let dir_fd = parent_dir
            .as_ref()
            .map_or(root_fd.as_raw_fd(), |f| f.as_raw_fd());
        let flags =
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC;
        let raw = unsafe { libc::openat(dir_fd, c_name.as_ptr(), flags) };
        if raw < 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ELOOP) {
                if !follow_leaf_symlink {
                    return Err(SYMLINK_WRITE_REFUSED.into());
                }
                if hops >= MAX_SYMLINK_HOPS {
                    return Err("Too many levels of symbolic links.".into());
                }
                let link_target =
                    readlink_at(dir_fd, &c_name).map_err(|_| FILE_CHANGED.to_owned())?;
                current_parts =
                    resolve_symlink_parts(base, &current_parts[..dir_count], &link_target)?;
                hops += 1;
                continue;
            }
            return Err(err.to_string());
        }

        let file = unsafe { std::fs::File::from_raw_fd(raw) };
        crate::tool_images::require_directory_mount(
            file.as_raw_fd(),
            crate::tool_images::mount_policy(),
        )
        .map_err(|e| e.to_string())?;
        let opened = file.metadata().map_err(|e| e.to_string())?;
        if !opened.is_file() {
            return Err(not_regular.into());
        }
        if link_count(&opened) > 1 {
            return Err(HARD_LINK_REFUSED.into());
        }
        let parent = match parent_dir {
            Some(dir) => dir,
            None => std::fs::File::from(root_fd.try_clone_to_owned().map_err(|e| e.to_string())?),
        };
        return Ok(PinnedFile {
            resolved: base.join(&rel_path),
            file,
            parent,
            parent_parts: current_parts[..dir_count].to_vec(),
            root_identity: checkout.identity(),
            file_name: c_name,
        });
    }
}

/// Re-walks the checkout-relative parent directory from `root` without following symlinks and
/// verifies both the live checkout root and live parent directory still match the pinned FDs.
#[cfg(unix)]
fn revalidate_pinned_parent_unix(root: &Path, pinned: &PinnedFile) -> Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

    let live_root = crate::checkout::open_checkout_dir(root).map_err(|_| WRITE_CONFLICT)?;
    if !live_root.identity().same_directory(&pinned.root_identity) {
        return Err(WRITE_CONFLICT.into());
    }
    let mut live_parent: Option<std::fs::File> = None;
    for part in &pinned.parent_parts {
        let c_name = CString::new(part.as_bytes()).map_err(|_| WRITE_CONFLICT)?;
        let dir_fd = live_parent
            .as_ref()
            .map_or(live_root.child_cwd_fd().as_raw_fd(), |f| f.as_raw_fd());
        let fd = crate::tool_images::open_local_directory_at(dir_fd, &c_name)
            .map_err(|_| WRITE_CONFLICT)?;
        live_parent = Some(std::fs::File::from(fd));
    }
    let pinned_parent_meta = pinned.parent.metadata().map_err(|_| WRITE_CONFLICT)?;
    let live_parent_dev_ino = match &live_parent {
        Some(dir) => {
            let meta = dir.metadata().map_err(|_| WRITE_CONFLICT)?;
            (meta.dev(), meta.ino())
        }
        None => {
            let root_file = std::fs::File::from(
                live_root
                    .child_cwd_fd()
                    .try_clone_to_owned()
                    .map_err(|_| WRITE_CONFLICT)?,
            );
            let meta = root_file.metadata().map_err(|_| WRITE_CONFLICT)?;
            (meta.dev(), meta.ino())
        }
    };
    if (pinned_parent_meta.dev(), pinned_parent_meta.ino()) != live_parent_dev_ino {
        return Err(WRITE_CONFLICT.into());
    }
    Ok(())
}

#[cfg(any(unix, windows))]
fn parse_relative_parts(path: &Path) -> Result<Vec<std::ffi::OsString>> {
    use std::path::Component;
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Symlink points outside the project".into());
            }
        }
    }
    Ok(parts)
}

#[cfg(any(unix, windows))]
fn has_git_component(parts: &[std::ffi::OsString]) -> bool {
    parts.iter().any(|part| {
        part.to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
    })
}

#[cfg(unix)]
fn is_symlink_at(dir_fd: std::os::fd::RawFd, name: &std::ffi::CStr) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            dir_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return false;
    }
    let stat = unsafe { stat.assume_init() };
    (stat.st_mode & libc::S_IFMT) == libc::S_IFLNK
}

#[cfg(unix)]
fn readlink_at(dir_fd: std::os::fd::RawFd, name: &std::ffi::CStr) -> std::io::Result<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let mut size = 256usize;
    loop {
        let mut buf = vec![0u8; size];
        let n = unsafe {
            libc::readlinkat(
                dir_fd,
                name.as_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
            )
        };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let n = n as usize;
        if n < buf.len() {
            return Ok(PathBuf::from(OsStr::from_bytes(&buf[..n])));
        }
        if size >= 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Symlink target is too long.",
            ));
        }
        size *= 2;
    }
}

#[cfg(unix)]
fn resolve_symlink_parts(
    base: &Path,
    parent_parts: &[std::ffi::OsString],
    target: &Path,
) -> Result<Vec<std::ffi::OsString>> {
    use std::path::Component;
    if target.is_absolute() {
        let mut abs = Vec::new();
        for component in target.components() {
            match component {
                Component::RootDir => abs.clear(),
                Component::CurDir => {}
                Component::ParentDir => {
                    abs.pop();
                }
                Component::Normal(part) => abs.push(part.to_os_string()),
                Component::Prefix(_) => return Err("Symlink points outside the project".into()),
            }
        }
        let mut normalized = PathBuf::from("/");
        for part in abs {
            normalized.push(part);
        }
        let rel = normalized
            .strip_prefix(base)
            .map(Path::to_path_buf)
            .ok()
            .or_else(|| {
                #[cfg(target_os = "macos")]
                {
                    if base.starts_with("/private")
                        && (normalized.starts_with("/var")
                            || normalized.starts_with("/tmp")
                            || normalized.starts_with("/etc"))
                    {
                        if let Ok(tail) = normalized.strip_prefix("/") {
                            return Path::new("/private")
                                .join(tail)
                                .strip_prefix(base)
                                .map(Path::to_path_buf)
                                .ok();
                        }
                    }
                }
                None
            })
            .ok_or("Symlink points outside the project")?;
        return parse_relative_parts(&rel);
    }

    let mut parts = parent_parts.to_vec();
    for component in target.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err("Symlink points outside the project".into());
                }
            }
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::RootDir | Component::Prefix(_) => {
                return Err("Symlink points outside the project".into());
            }
        }
    }
    Ok(parts)
}

#[cfg(windows)]
struct PinnedFileWin {
    resolved: PathBuf,
    file: std::fs::File,
    parent: crate::checkout::CheckoutDir,
    file_name: std::ffi::OsString,
    attributes: u32,
}

#[cfg(windows)]
fn open_checked(
    root: &Path,
    path: &str,
    full: bool,
    not_regular: &str,
) -> Result<(PathBuf, std::fs::File)> {
    // Reads confine like Design but accept UNC paths and mapped drives; writes keep the local rule.
    let pinned =
        crate::checkout::with_any_mount(|| open_pinned_windows(root, path, full, not_regular))?;
    Ok((pinned.resolved, pinned.file))
}

/// Walks every directory component from the pinned checkout root using delete-deny ancestor
/// handles (`CheckoutDir::open_child`, which opens with `FILE_FLAG_BACKUP_SEMANTICS |
/// FILE_FLAG_OPEN_REPARSE_POINT` without `FILE_SHARE_DELETE` and rejects reparse points), then
/// opens the final file without following reparse points and verifies its final path stays inside
/// the pinned parent directory. Never calls `canonicalize()`.
#[cfg(windows)]
fn open_pinned_windows(
    root: &Path,
    path: &str,
    full: bool,
    not_regular: &str,
) -> Result<PinnedFileWin> {
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    let parts = parse_relative_parts(Path::new(path))?;
    if parts.is_empty() {
        return Err(not_regular.into());
    }
    // A colon can introduce a drive prefix when a component is joined, or an NTFS stream.
    if has_git_component(&parts) || parts.iter().any(|part| part.to_string_lossy().contains(':')) {
        return Err("That file is not available.".into());
    }
    let rel_path: PathBuf = parts.iter().collect();
    if !full && (is_secret_path(Path::new(path)) || is_secret_path(&rel_path)) {
        return Err(SECRET_REFUSED.into());
    }

    let checkout = crate::checkout::open_checkout_dir(root)?;
    let base = checkout.canonical_path().to_path_buf();
    let dir_count = parts.len() - 1;
    let mut parent = checkout;
    for part in &parts[..dir_count] {
        parent = parent.open_child(part)?;
    }

    let file_name = parts[dir_count].clone();
    let candidate = parent.canonical_path().join(&file_name);
    let file = open_no_follow(&candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidInput {
            FILE_CHANGED.to_owned()
        } else {
            e.to_string()
        }
    })?;
    let info = windows_file_info(&file).map_err(|e| e.to_string())?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(FILE_CHANGED.into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
        || !file.metadata().map_err(|e| e.to_string())?.is_file()
    {
        return Err(not_regular.into());
    }
    if windows_link_count(&info) > 1 {
        return Err(HARD_LINK_REFUSED.into());
    }
    let final_path =
        crate::checkout::CheckoutDir::windows_final_path(&file).map_err(|e| e.to_string())?;
    if final_path.parent() != Some(parent.canonical_path()) {
        return Err("Symlink points outside the project".into());
    }
    let final_inside = final_path
        .strip_prefix(&base)
        .map_err(|_| "Symlink points outside the project")?;
    if final_inside.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
    }) {
        return Err("That file is not available.".into());
    }
    if !full && is_secret_path(&final_path) {
        return Err(SECRET_REFUSED.into());
    }
    Ok(PinnedFileWin {
        resolved: final_path,
        file,
        parent,
        file_name,
        attributes: info.dwFileAttributes,
    })
}

#[cfg(not(any(unix, windows)))]
fn open_checked(
    _root: &Path,
    _path: &str,
    _full: bool,
    _not_regular: &str,
) -> Result<(PathBuf, std::fs::File)> {
    Err("Unsupported platform.".into())
}

/// Opens without following a symlink or reparse point at the last component, and without
/// blocking on a FIFO.
#[cfg_attr(all(unix, not(test)), allow(dead_code))]
fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[cfg(unix)]
fn link_count(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}

#[cfg(windows)]
fn windows_file_info(
    file: &std::fs::File,
) -> std::io::Result<windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(info)
}

#[cfg(windows)]
fn windows_link_count(
    info: &windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION,
) -> u64 {
    u64::from(info.nNumberOfLinks)
}

#[cfg(windows)]
fn windows_set_file_information(
    file: &std::fs::File,
    class: i32,
    data: *const std::ffi::c_void,
    size: u32,
) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            class: i32,
            data: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    if unsafe { SetFileInformationByHandle(file.as_raw_handle(), class, data, size) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn windows_set_readonly_by_handle(
    file: &std::fs::File,
    current_attributes: u32,
    readonly: bool,
) -> std::io::Result<()> {
    const FILE_BASIC_INFO_CLASS: i32 = 0;
    const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
    #[repr(C)]
    struct BasicInfo {
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
    }
    let attributes = if readonly {
        current_attributes | FILE_ATTRIBUTE_READONLY
    } else {
        current_attributes & !FILE_ATTRIBUTE_READONLY
    };
    let info = BasicInfo {
        creation_time: 0,
        last_access_time: 0,
        last_write_time: 0,
        change_time: 0,
        file_attributes: attributes,
    };
    windows_set_file_information(
        file,
        FILE_BASIC_INFO_CLASS,
        (&info as *const BasicInfo).cast(),
        std::mem::size_of::<BasicInfo>() as u32,
    )
}

#[cfg(windows)]
fn windows_rename_by_handle(
    file: &std::fs::File,
    parent: &crate::checkout::CheckoutDir,
    name: &std::ffi::OsStr,
    replace_if_exists: bool,
) -> std::io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::ffi::OsStrExt,
    };
    const FILE_RENAME_INFO_CLASS: i32 = 3;
    #[repr(C)]
    struct RenameInfo {
        replace_if_exists: u32,
        root_directory: *mut std::ffi::c_void,
        name_length: u32,
        name: [u16; 32768],
    }
    let mut info = Box::new(RenameInfo {
        replace_if_exists: u32::from(replace_if_exists),
        root_directory: parent.windows_raw_handle(),
        name_length: 0,
        name: [0; 32768],
    });
    let mut length = 0usize;
    for unit in name.encode_wide() {
        if matches!(unit, 0 | 47 | 58 | 92) || length == info.name.len() - 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Invalid destination file name.",
            ));
        }
        info.name[length] = unit;
        length += 1;
    }
    if length == 0 || name == "." || name == ".." {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid destination file name.",
        ));
    }
    info.name_length = (length * size_of::<u16>()) as u32;
    let size = offset_of!(RenameInfo, name) + (length + 1) * size_of::<u16>();
    windows_set_file_information(
        file,
        FILE_RENAME_INFO_CLASS,
        (&*info as *const RenameInfo).cast(),
        size as u32,
    )
}

#[cfg(windows)]
fn windows_delete_by_handle(file: &std::fs::File) -> std::io::Result<()> {
    use windows::Win32::Storage::FileSystem::{FileDispositionInfo, FILE_DISPOSITION_INFO};
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    windows_set_file_information(
        file,
        FileDispositionInfo.0,
        (&disposition as *const FILE_DISPOSITION_INFO).cast(),
        std::mem::size_of_val(&disposition) as u32,
    )
}

/// Reads up to `limit` bytes from the handle; None when the file is (or grew) larger.
fn read_bounded(file: impl std::io::Read, limit: u64) -> Result<Option<Vec<u8>>> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

fn read_text_from_file(file: &std::fs::File) -> Result<String> {
    if file.metadata().map_err(|e| e.to_string())?.len() > TEXT_LIMIT {
        return Err(TEXT_TOO_LARGE.into());
    }
    let bytes = read_bounded(file, TEXT_LIMIT)?.ok_or(TEXT_TOO_LARGE)?;
    if bytes.contains(&0) {
        return Err("Binary files cannot be previewed as text".into());
    }
    String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".into())
}

/// `files.read`'s text, from the checked handle, with `workspace::read_file`'s rules.
fn read_text_checked(root: &Path, path: &str, full: bool) -> Result<String> {
    let (_, file) = open_checked(root, path, full, TEXT_NOT_REGULAR)?;
    read_text_from_file(&file)
}

/// A workspace image as a `data:` URL, from the checked handle, with `workspace::image_data_url`'s
/// type and size rules (the type comes from the resolved file's extension).
fn image_data_url_checked(root: &Path, path: &str, full: bool) -> Result<String> {
    use base64::Engine;
    let (opened, file) = open_checked(root, path, full, IMAGE_UNAVAILABLE)?;
    let mime = image_mime(&opened)?;
    if file.metadata().map_err(|e| e.to_string())?.len() > IMAGE_LIMIT {
        return Err(IMAGE_UNAVAILABLE.into());
    }
    let bytes = read_bounded(file, IMAGE_LIMIT)?.ok_or(IMAGE_UNAVAILABLE)?;
    let sniffed = crate::tool_images::validate_raster_bytes(&bytes, Some(mime))?;
    Ok(format!(
        "data:{sniffed};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

fn image_mime(target: &Path) -> Result<&'static str> {
    Ok(match target.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
            _ => return Err("Only PNG, JPEG, GIF and WebP images can be shown".into()),
    })
}

// ---- files.search / files.grep ----

#[derive(Debug, PartialEq)]
struct Search {
    target: Target,
    query: String,
}

impl Run for Search {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (_, root) = resolve(&ctx.state(), &self.target).await?;
            let full = device_has_full(&ctx);
            let query = self.query;
            crate::blocking(move || {
                allow_root(&root, full)?;
                with_file_root_protection(full, || {
                    let entries = crate::workspace::search_files(&root, query, Some(MAX_SEARCH))?;
                    let shown = |path: &str| {
                        !into_git(&root, path)
                            && (full || !is_secret(&root, path))
                            && allow_file_name(&root, path, full).is_ok()
                    };
                    let entries: Vec<Value> = entries.into_iter().filter(|e| shown(&e.path)).take(MAX_SEARCH).map(|e| json!({"name": e.name, "path": e.path, "dir": e.is_dir})).collect();
                    Ok(json!({"entries": entries}))
                })
            })
            .await
        })
    }
}

#[derive(Debug, PartialEq)]
struct Grep {
    target: Target,
    query: String,
    match_case: bool,
    whole_word: bool,
    regex: bool,
}

/// Pre-read path filter for `files.grep`: rejects `.git` components and secret paths (when not
/// Full) before any file is opened or read.
fn grep_path_allowed(rel: &str, full: bool) -> bool {
    let rel_path = Path::new(rel);
    !rel_path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
    }) && (full || !is_secret_path(rel_path))
}

impl Run for Grep {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (_, root) = resolve(&ctx.state(), &self.target).await?;
            let full = device_has_full(&ctx);
            let Grep { query, match_case, whole_word, regex, .. } = *self;
            crate::blocking(move || {
                allow_root(&root, full)?;
                // Hard-linked files, `.git` paths and (below Full) secret paths are rejected
                // before opening/reading any file, with post-filtering kept for defense in depth.
                let result = with_file_root_protection(full, || {
                    crate::workspace::search_text_for_phone(
                        &root, &query, match_case, whole_word, regex,
                        |rel| grep_path_allowed(rel, full),
                    )
                })?;
                let mut result = serde_json::to_value(result).map_err(|e| e.to_string())?;
                if let Some(files) = result["files"].as_array_mut() {
                    let hidden = |path: &str| into_git(&root, path) || (!full && is_secret(&root, path));
                    files.retain(|file| !file["path"].as_str().is_some_and(hidden));
                }
                Ok(bound_grep(result, MAX_GREP_FILES, MAX_GREP_LINES))
            })
            .await
        })
    }
}

// ---- files.write ----

/// Lowercase hex SHA-256 of a file's text: the version `files.read` reports and `files.write` checks.
pub(crate) fn content_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, PartialEq)]
struct Write {
    target: Target,
    path: String,
    text: String,
    base_hash: String,
}

const DESIGN_DOC_HIDDEN: &str = "DESIGN.md cannot contain hidden or control characters.";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConnectDesignChange {
    kind: crate::design::ChangeKind,
    board: Option<String>,
    is_design_doc: bool,
}

fn normalized_relative_segments(path: &str) -> Option<Vec<String>> {
    use std::path::Component;
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let mut segments = Vec::new();
    for part in Path::new(&normalized).components() {
        match part {
            Component::Normal(name) => {
                let name = name.to_str()?;
                #[cfg(windows)]
                let name = name.trim_end_matches([' ', '.']);
                if name.is_empty() {
                    return None;
                }
                segments.push(name.to_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!segments.is_empty()).then_some(segments)
}

fn connect_design_change_for_segments(segments: &[String]) -> ConnectDesignChange {
    if segments.len() == 3 {
        let file = segments[2].as_str();
        if file.eq_ignore_ascii_case("tokens.json") || file.eq_ignore_ascii_case("system.md") {
            return ConnectDesignChange {
                kind: crate::design::ChangeKind::System,
                board: None,
                is_design_doc: false,
            };
        }
        if file.eq_ignore_ascii_case("comments.json") {
            return ConnectDesignChange {
                kind: crate::design::ChangeKind::Comments,
                board: None,
                is_design_doc: false,
            };
        }
        if file.eq_ignore_ascii_case("canvas.json") {
            return ConnectDesignChange {
                kind: crate::design::ChangeKind::Canvas,
                board: None,
                is_design_doc: false,
            };
        }
        if file.to_ascii_lowercase().ends_with(".html") {
            return ConnectDesignChange {
                kind: crate::design::ChangeKind::Board,
                board: Some(file.to_owned()),
                is_design_doc: false,
            };
        }
    }
    ConnectDesignChange {
        kind: crate::design::ChangeKind::Board,
        board: None,
        is_design_doc: false,
    }
}

fn classify_connect_design_path(path: &str) -> Option<ConnectDesignChange> {
    let segments = normalized_relative_segments(path)?;
    if segments.len() == 1 && segments[0].eq_ignore_ascii_case(crate::design::DESIGN_DOC_FILE) {
        return Some(ConnectDesignChange {
            kind: crate::design::ChangeKind::System,
            board: None,
            is_design_doc: true,
        });
    }
    if segments.len() >= 2
        && segments[0].eq_ignore_ascii_case(".pandacode")
        && segments[1].eq_ignore_ascii_case("design")
    {
        return Some(connect_design_change_for_segments(&segments));
    }
    None
}

fn design_changed_payload(
    project_id: &str,
    session_id: Option<&str>,
    change: &ConnectDesignChange,
) -> Value {
    let mut payload = json!({
        "projectId": project_id,
        "sessionId": session_id,
        "kind": change.kind.as_str(),
    });
    if let Some(board) = &change.board {
        payload["board"] = json!(board);
    }
    payload
}

#[allow(clippy::too_many_arguments)]
fn write_text_for_target(
    store: &StdMutex<crate::storage::Store>,
    project_id: &str,
    session_id: Option<&str>,
    root: &Path,
    path: &str,
    text: &str,
    base_hash: &str,
    full: bool,
) -> Result<(Value, Option<ConnectDesignChange>)> {
    let lexical_design = classify_connect_design_path(path);
    if let Some(change) = &lexical_design {
        if let Some(session_id) = session_id {
            let store = store.lock().map_err(|error| error.to_string())?;
            crate::design::require_design_editable(&store.session(session_id)?)?;
        }
        if change.is_design_doc && crate::design::has_disallowed_invisible(text, true) {
            return Err(DESIGN_DOC_HIDDEN.into());
        }
    }
    // Lock order: Checkout -> (Gate -> Store, released before disk I/O) -> FILE_WRITE_LOCKS -> per-file lock.
    crate::checkout::with_checkout_write_lock(root, || {
        crate::checkout::in_checkout(root, |locked| {
            let resolved_design_doc = crate::resolve_workspace_design_doc_in(locked, path)?;
            let design_change = if resolved_design_doc {
                Some(ConnectDesignChange {
                    kind: crate::design::ChangeKind::System,
                    board: None,
                    is_design_doc: true,
                })
            } else {
                let segments = normalized_relative_segments(path);
                let normalized = segments.as_ref().map(|segs| segs.join("/"));
                let check_path = normalized.as_deref().unwrap_or(path);
                lexical_design.clone().or_else(|| {
                    crate::design::names_design_entry(locked, Path::new(check_path)).then(|| {
                        segments
                            .as_deref()
                            .map(connect_design_change_for_segments)
                            .unwrap_or(ConnectDesignChange {
                                kind: crate::design::ChangeKind::Board,
                                board: None,
                                is_design_doc: false,
                            })
                    })
                })
            };
            if let Some(change) = &design_change {
                if change.is_design_doc && crate::design::has_disallowed_invisible(text, true) {
                    return Err(DESIGN_DOC_HIDDEN.into());
                }
                let reply = crate::checkout::with_local_only(|| {
                    crate::checkout::require_local_mount_in(locked)?;
                    let conflict = || crate::checkout::CHECKOUT_CHANGED.to_owned();
                    let stored = {
                        let store =
                            crate::task_mode_gate::read_then_lock(store).map_err(|_| conflict())?;
                        if let Some(session_id) = session_id {
                            let session = store.session(session_id).map_err(|_| conflict())?;
                            crate::design::require_design_editable(&session)?;
                        }
                        crate::checkout::StoredCheckout::from_store(&store, project_id, session_id)
                            .map_err(|_| conflict())?
                    };
                    let active = stored
                        .resolve()
                        .and_then(|active| crate::checkout::open_checkout_dir(&active))
                        .map_err(|_| conflict())?;
                    if active.identity() != locked.identity() || active.token() != locked.token() {
                        return Err(conflict());
                    }
                    write_text(locked.canonical_path(), path, text, base_hash, full)
                })?;
                Ok((reply, design_change))
            } else {
                let reply = write_text(locked.canonical_path(), path, text, base_hash, full)?;
                Ok((reply, None))
            }
        })
    })
}

impl Run for Write {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            // Saving can plant hooks (`.claude/settings.json`, `.husky/*`) that run later as the
            // user, so it needs the host's Full access like a shell does.
            super::terminal::require_full_access_to(ctx.full_access, super::terminal::EDIT_FILES)?;
            let (project_id, root) = resolve(&ctx.state(), &self.target).await?;
            refuse_running_in(&ctx, &root).await?;
            let full = device_has_full(&ctx);
            let store = ctx.state().store.clone();
            let Write { target, path, text, base_hash } = *self;
            let session_id = match &target {
                Target::Task(id) => Some(id.clone()),
                Target::Project(_) => None,
            };
            let project_id_for_write = project_id.clone();
            let session_id_for_write = session_id.clone();
            let (reply, design_change) = crate::blocking(move || {
                write_text_for_target(
                    &store,
                    &project_id_for_write,
                    session_id_for_write.as_deref(),
                    &root,
                    &path,
                    &text,
                    &base_hash,
                    full,
                )
            })
            .await?;
            use tauri::Emitter as _;
            let _ = ctx.app.emit("sessions-changed", ());
            if let Some(change) = design_change {
                let _ = ctx.app.emit(
                    "design-changed",
                    design_changed_payload(&project_id, session_id.as_deref(), &change),
                );
            }
            Ok(reply)
        })
    }
}

/// Refuses while an agent runs in `root`: a task's worktree, or a main checkout a task works in.
async fn refuse_running_in(ctx: &Ctx<'_>, root: &Path) -> Result<()> {
    if running_in(ctx, root).await? {
        return Err(WRITE_RUNNING.into());
    }
    Ok(())
}

/// Whether an agent runs in `root`, literally or canonically (`git.discard` asks too).
pub(super) async fn running_in(ctx: &Ctx<'_>, root: &Path) -> Result<bool> {
    let state = ctx.state();
    let running: Vec<String> = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.keys().cloned().collect();
    let store = state.store.clone();
    let root = root.to_path_buf();
    crate::blocking(move || {
        let paths = {
            let store = store.lock().map_err(|e| e.to_string())?;
            let mut paths = Vec::with_capacity(running.len());
            for id in &running {
                let task = super::super::host::task_reads::checkout(&store, id)?;
                if task.remote_device.is_none() {
                    paths.push(store.workspace_paths(&task.project_id, Some(id))?);
                }
            }
            paths
        };
        let others = paths.into_iter().map(|(project, worktree)| crate::storage::resolve_workspace_root(project, worktree))
            .collect::<Result<Vec<_>>>()?;
        Ok(any_same_checkout(&root, &others))
    }).await
}

/// Whether any of `others` is `root`, literally or once both are canonical.
fn any_same_checkout(root: &Path, others: &[PathBuf]) -> bool {
    let canonical = std::cell::OnceCell::new();
    others.iter().any(|other| other == root || other.canonicalize().ok().is_some_and(|a| canonical.get_or_init(|| root.canonicalize().ok()).as_ref() == Some(&a)))
}

/// Saves `text` over an existing text file under `root` when it still hashes to `base_hash`.
/// Writes go one at a time, through a temporary sibling renamed over the file (keeping its mode).
fn write_text(root: &Path, path: &str, text: &str, base_hash: &str, full: bool) -> Result<Value> {
    write_text_with_hook(root, path, text, base_hash, full, || {})
}

type FileWriteLocks = StdMutex<HashMap<PathBuf, Weak<StdMutex<()>>>>;
static FILE_WRITE_LOCKS: LazyLock<FileWriteLocks> = LazyLock::new(StdMutex::default);

fn write_text_with_hook(
    root: &Path,
    path: &str,
    text: &str,
    base_hash: &str,
    full: bool,
    before_publish: impl FnOnce(),
) -> Result<Value> {
    let map_read_error = |error: String| match unreadable(path, &error) {
        Some(_) if error.starts_with("File exceeds") => "This file is too large to edit on the phone.".to_owned(),
        Some(_) => "Only text files can be edited on the phone.".to_owned(),
        None => error,
    };

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (root, path, text, base_hash, full, map_read_error, before_publish);
        Err("Unsupported platform.".into())
    }

    #[cfg(any(unix, windows))]
    {
    #[cfg(unix)]
    let key = open_pinned_unix(root, path, full, TEXT_NOT_REGULAR, false)
        .map_err(map_read_error)?
        .resolved;
    #[cfg(windows)]
    let key = open_pinned_windows(root, path, full, TEXT_NOT_REGULAR)
        .map_err(map_read_error)?
        .resolved;
    let lock = {
        let mut locks = FILE_WRITE_LOCKS.lock().map_err(|e| e.to_string())?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        let entry = locks.entry(key.clone()).or_default();
        if let Some(lock) = entry.upgrade() {
            lock
        } else {
            let lock = Arc::new(StdMutex::new(()));
            *entry = Arc::downgrade(&lock);
            lock
        }
    };
    let _write = lock.lock().map_err(|e| e.to_string())?;

    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::io::Write as _;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::MetadataExt;

        let pinned = open_pinned_unix(root, path, full, TEXT_NOT_REGULAR, false)
            .map_err(map_read_error)?;
        if pinned.resolved != key {
            return Err(WRITE_CONFLICT.into());
        }
        let original = pinned.file.metadata().map_err(|e| e.to_string())?;
        let orig_dev_ino = (original.dev(), original.ino());
        #[allow(clippy::unnecessary_cast)]
        let mode = (original.mode() & 0o7777) as libc::mode_t;
        let current = read_text_from_file(&pinned.file).map_err(map_read_error)?;
        if content_hash(&current) != base_hash {
            // A retry of a save that already landed (the reply was lost): the file already holds
            // exactly this text, so answer as the first save did instead of a conflict.
            if current == text {
                return Ok(json!({"path": path, "hash": content_hash(text), "total": text.len()}));
            }
            return Err(WRITE_CONFLICT.into());
        }
        let name = pinned
            .file_name
            .to_str()
            .map_err(|_| "That file is not available.")?;
        let tmp_name = CString::new(format!(
            ".{name}.pandacode-{}.tmp",
            uuid::Uuid::new_v4().simple()
        ))
        .map_err(|_| "That file is not available.")?;
        let dir_fd = pinned.parent.as_raw_fd();
        pinned.file.try_lock().map_err(|_| WRITE_CONFLICT)?;
        let raw_tmp = unsafe {
            libc::openat(
                dir_fd,
                tmp_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                libc::c_uint::from(mode),
            )
        };
        if raw_tmp < 0 {
            let error = std::io::Error::last_os_error();
            let _ = pinned.file.unlock();
            return Err(format!("Couldn't save {path}: {error}"));
        }
        let mut tmp_file = unsafe { std::fs::File::from_raw_fd(raw_tmp) };
        let save_error = |error: std::io::Error| format!("Couldn't save {path}: {error}");
        let saved = (|| {
            tmp_file.write_all(text.as_bytes()).map_err(save_error)?;
            if unsafe { libc::fchmod(tmp_file.as_raw_fd(), mode) } != 0 {
                return Err(save_error(std::io::Error::last_os_error()));
            }
            before_publish();
            revalidate_pinned_parent_unix(root, &pinned)?;
            let raw_live = unsafe {
                libc::openat(
                    dir_fd,
                    pinned.file_name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if raw_live < 0 {
                return Err(WRITE_CONFLICT.into());
            }
            let live = unsafe { std::fs::File::from_raw_fd(raw_live) };
            let meta = live.metadata().map_err(|_| WRITE_CONFLICT)?;
            if !meta.is_file()
                || meta.nlink() != 1
                || (meta.dev(), meta.ino()) != orig_dev_ino
                || content_hash(&read_text_from_file(&live).map_err(|_| WRITE_CONFLICT)?)
                    != base_hash
            {
                return Err(WRITE_CONFLICT.into());
            }
            if unsafe {
                libc::renameat(dir_fd, tmp_name.as_ptr(), dir_fd, pinned.file_name.as_ptr())
            } != 0
            {
                return Err(save_error(std::io::Error::last_os_error()));
            }
            Ok(())
        })();
        let _ = pinned.file.unlock();
        if let Err(error) = saved {
            unsafe {
                libc::unlinkat(dir_fd, tmp_name.as_ptr(), 0);
            }
            return Err(error);
        }
        Ok(json!({"path": path, "hash": content_hash(text), "total": text.len()}))
    }

    #[cfg(windows)]
    {
        use std::io::Write as _;
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        const GENERIC_READ: u32 = 0x8000_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const DELETE: u32 = 0x0001_0000;
        const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;

        let pinned =
            open_pinned_windows(root, path, full, TEXT_NOT_REGULAR).map_err(map_read_error)?;
        if pinned.resolved != key {
            return Err(WRITE_CONFLICT.into());
        }
        let readonly = pinned.attributes & FILE_ATTRIBUTE_READONLY != 0;
        let identity = |info: windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION| {
            (
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            )
        };
        let original = identity(windows_file_info(&pinned.file).map_err(|e| e.to_string())?);
        let current = read_text_from_file(&pinned.file).map_err(map_read_error)?;
        if content_hash(&current) != base_hash {
            // A retry of a save that already landed (the reply was lost): the file already holds
            // exactly this text, so answer as the first save did instead of a conflict.
            if current == text {
                return Ok(json!({"path": path, "hash": content_hash(text), "total": text.len()}));
            }
            return Err(WRITE_CONFLICT.into());
        }
        let mut tmp_name = std::ffi::OsString::from(".");
        tmp_name.push(&pinned.file_name);
        tmp_name.push(format!(".pandacode-{}.tmp", uuid::Uuid::new_v4().simple()));
        let tmp_path = pinned.parent.canonical_path().join(&tmp_name);
        let mut tmp_file = std::fs::OpenOptions::new()
            .write(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|error| format!("Couldn't save {path}: {error}"))?;
        let mut renamed = false;
        let save_error = |error: std::io::Error| format!("Couldn't save {path}: {error}");
        let saved = (|| {
            let tmp_final =
                crate::checkout::CheckoutDir::windows_final_path(&tmp_file).map_err(save_error)?;
            let tmp_info = windows_file_info(&tmp_file).map_err(save_error)?;
            if tmp_final.parent() != Some(pinned.parent.canonical_path())
                || tmp_info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            {
                return Err(save_error(std::io::Error::other(FILE_CHANGED)));
            }
            tmp_file.write_all(text.as_bytes()).map_err(save_error)?;
            drop(pinned.file);
            before_publish();
            let candidate = pinned.parent.canonical_path().join(&pinned.file_name);
            let live = open_no_follow(&candidate).map_err(|_| WRITE_CONFLICT)?;
            let info = windows_file_info(&live).map_err(|_| WRITE_CONFLICT)?;
            if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                || windows_link_count(&info) != 1
                || identity(info) != original
                || !live.metadata().map_err(|_| WRITE_CONFLICT)?.is_file()
                || content_hash(&read_text_from_file(&live).map_err(|_| WRITE_CONFLICT)?)
                    != base_hash
            {
                return Err(WRITE_CONFLICT.into());
            }
            drop(live);
            windows_rename_by_handle(&tmp_file, &pinned.parent, &pinned.file_name, true)
                .map_err(save_error)?;
            renamed = true;
            if readonly {
                windows_set_readonly_by_handle(&tmp_file, tmp_info.dwFileAttributes, true)
                    .map_err(save_error)?;
            }
            Ok(())
        })();
        if let Err(error) = saved {
            if !renamed {
                let _ = windows_delete_by_handle(&tmp_file);
            }
            return Err(error);
        }
        Ok(json!({"path": path, "hash": content_hash(text), "total": text.len()}))
    }
    }
}

/// The new text: at most [`WRITE_LIMIT`] bytes and no NUL (it must stay a text file). Empty is fine.
fn write_text_param(params: &Value) -> Result<String> {
    let text = params.get("text").and_then(Value::as_str).ok_or("Missing text.")?;
    if text.len() > WRITE_LIMIT {
        return Err("This file is too large to save from the phone (64 KB at most).".into());
    }
    if text.contains('\0') {
        return Err("Only text can be saved.".into());
    }
    Ok(text.to_owned())
}

fn hash_param(params: &Value) -> Result<String> {
    let hash = params.get("baseHash").and_then(Value::as_str).unwrap_or_default();
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("Reload the file before saving.".into());
    }
    Ok(hash.to_owned())
}

/// Whether `path` resolves (through symlinks) into a `.git` folder or file under `root`, which
/// `path_param`'s textual `.git` check cannot see. Unresolvable paths are left to the readers.
fn into_git(root: &Path, path: &str) -> bool {
    let (Ok(root), Ok(resolved)) = (root.canonicalize(), root.join(path).canonicalize()) else { return false };
    resolved.strip_prefix(&root).is_ok_and(|inside| inside.components().any(|part| part.as_os_str().to_str().is_some_and(|name| name.eq_ignore_ascii_case(".git"))))
}

/// Refuses a path that resolves into `.git` (as `path_param` refuses one that names it).
fn outside_git(root: &Path, path: &str) -> Result<()> {
    if into_git(root, path) {
        return Err("That file is not available.".into());
    }
    Ok(())
}

fn required_path(params: &Value) -> Result<String> {
    path_param(params, "path")?.ok_or_else(|| "Missing path.".into())
}

fn parse_list(p: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(List { target: target_param(p)?, path: path_param(p, "path")? }))
}
fn parse_read(p: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Read { target: target_param(p)?, path: required_path(p)?, offset: offset_param(p)? }))
}
fn parse_image(p: &Value) -> Result<Box<dyn Run>> {
    let path = required_path(p)?;
    if !is_image(&path) {
        return Err("Only PNG, JPEG, GIF, WebP and SVG images can be shown.".into());
    }
    Ok(Box::new(Image { target: target_param(p)?, path, offset: offset_param(p)? }))
}
fn parse_write(p: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Write { target: target_param(p)?, path: required_path(p)?, text: write_text_param(p)?, base_hash: hash_param(p)? }))
}
fn parse_search(p: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Search { target: target_param(p)?, query: query_param(p)? }))
}
fn parse_grep(p: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Grep {
        target: target_param(p)?,
        query: query_param(p)?,
        match_case: flag_param(p, "matchCase")?,
        whole_word: flag_param(p, "wholeWord")?,
        regex: flag_param(p, "regex")?,
    }))
}

pub(crate) const METHODS: &[Method] = &[
    Method { name: "projects.list", access: Access::View, read_only: true, parse: |_| Ok(Box::new(Projects)) },
    Method { name: "files.list", access: Access::View, read_only: true, parse: parse_list },
    Method { name: "files.read", access: Access::View, read_only: true, parse: parse_read },
    Method { name: "files.image", access: Access::View, read_only: true, parse: parse_image },
    Method { name: "files.search", access: Access::View, read_only: true, parse: parse_search },
    Method { name: "files.grep", access: Access::View, read_only: true, parse: parse_grep },
    Method { name: "files.write", access: Access::Full, read_only: false, parse: parse_write },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_list_uses_the_saved_display_name_or_folder_name() {
        let (state, project_id) = crate::concurrent_task_tests::test_state();
        let folder = state.store.lock().unwrap().project(&project_id).unwrap().name;

        for (saved, expected) in [("Workbench HQ", "Workbench HQ"), ("", folder.as_str())] {
            state.store.lock().unwrap().set_project_display_name(&project_id, saved).unwrap();
            let reply = projects_list(&state.store).unwrap();
            assert_eq!(reply["projects"][0]["id"], project_id);
            assert_eq!(reply["projects"][0]["name"], expected);
            assert_eq!(reply["projects"][0]["displayName"], expected);
        }
    }

    #[test]
    fn running_checkouts_match_literally_or_canonically() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-same-{}", uuid::Uuid::new_v4().simple()));
        let root = dir.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir(&root).unwrap();
        let elsewhere = dir.join("other");
        std::fs::create_dir(&elsewhere).unwrap();
        assert!(any_same_checkout(&root, std::slice::from_ref(&root)));
        assert!(any_same_checkout(&root, &[elsewhere.clone(), root.join(".")]), "the same folder, spelled differently");
        assert!(!any_same_checkout(&root, &[elsewhere, dir.join("missing")]));
        assert!(!any_same_checkout(&root, &[]));
        std::fs::remove_dir_all(&dir).unwrap();
        let source = include_str!("files.rs");
        let body = &source[source.find("async fn refuse_running_in").unwrap()..];
        assert!(body.find("crate::blocking(").unwrap() < body.find("any_same_checkout(&root").unwrap(), "canonicalizing runs off the async runtime");
    }

    fn parse(name: &str, params: Value) -> Result<Box<dyn Run>> {
        (super::super::find(name).unwrap().parse)(&params)
    }

    #[test]
    fn every_files_method_is_read_only_view_but_write() {
        let write = super::super::find("files.write").unwrap();
        assert_eq!(write.access, Access::Full);
        assert!(!write.read_only);
        for method in METHODS.iter().filter(|m| m.name != "files.write") {
            assert_eq!(method.access, Access::View, "{}", method.name);
            assert!(method.read_only, "{}", method.name);
        }
    }

    /// Round 20: build-tool and sync-tool credentials, password databases, the legacy Docker
    /// login and the `hub` CLI's token.
    #[test]
    fn round_20_secret_files_are_recognised() {
        for path in ["home/.m2/settings.xml", ".M2/Settings.xml", "gradle.properties", "app/Gradle.Properties", ".yarnrc", "pip.conf", ".config/pip/pip.conf", ".config/rclone/rclone.conf", "vault/Passwords.KDBX", ".dockercfg", ".config/hub", "home/.Config/Hub"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["settings.xml", "maven/settings.xml", "gradle.properties.md/readme", "docs/pip.md", "hub", "config/hub", "rclone.md", "kdbx.txt"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn round_21_secret_files_are_recognised() {
        for path in [
            ".gemini/oauth_creds.json",
            "home/.Gemini/OAuth_Creds.json",
            ".qwen/oauth_creds.json",
            ".config/gcloud/legacy_credentials/me@example.com/adc.json",
            "gcloud/Legacy_Credentials/a/b/adc.json",
            ".azure/msal_token_cache.json",
            ".config/github-copilot/apps.json",
            ".netlify/config.json",
            "home/.wrangler/config/default.toml",
            ".wrangler/config/default.toml",
        ] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in [
            "oauth_creds.json",
            "gemini/oauth_creds.json",
            "src/adc.json",
            "gcloud/adc.json",
            "legacy_credentials/adc.json",
            "gcloud/legacy_credentials/readme.md",
            "apps.json",
            "copilot/apps.json",
            "netlify/config.json",
            "wrangler/config/default.toml",
            "config/default.toml",
            "x.wrangler/config/default.toml",
        ] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn round_22_secret_files_are_recognised() {
        for path in [
            ".local/share/fish/fish_history",
            ".psql_history",
            "home/.MySQL_History",
            ".node_repl_history",
            ".sqlite_history",
            ".irb_history",
            ".huggingface/token",
            ".cache/huggingface/token",
            "Library/Application Support/ngrok/ngrok.yml",
            ".config/github-copilot/hosts.json",
            ".config/configstore/firebase-tools.json",
            ".config/stripe/config.toml",
            "home/.Fly/Config.yml",
        ] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["token", "src/token", "hosts.json", "copilot/hosts.json", "firebase-tools.json", "stripe/config.toml", "fly/config.yml", "config.yml", "history.md"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
    }

    /// Round 22: `/`, the home folder and its ancestors expose the home folder; a folder inside
    /// it, a sibling and a folder elsewhere do not.
    #[test]
    fn a_home_rooted_project_is_full_only() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-home-{}", uuid::Uuid::new_v4().simple()));
        let home = dir.join("users/me");
        std::fs::create_dir_all(home.join("code/app")).unwrap();
        std::fs::create_dir_all(dir.join("users/meet")).unwrap();
        let home_ref = Some(home.as_path());
        assert!(exposes_home(Path::new("/"), home_ref));
        assert!(exposes_home(Path::new("/"), None), "the file system root needs no home to be refused");
        assert!(exposes_home(&home, home_ref));
        assert!(exposes_home(&home.join("code/.."), home_ref), "spelled with `..`");
        assert!(exposes_home(&dir.join("users"), home_ref));
        assert!(exposes_home(&dir, home_ref));
        assert!(!exposes_home(&home.join("code/app"), home_ref));
        assert!(!exposes_home(&dir.join("users/meet"), home_ref), "a sibling whose name starts with home's");
        assert!(!exposes_home(&home.join("code/app"), None));
        #[cfg(unix)]
        {
            let link = dir.join("link-to-home");
            std::os::unix::fs::symlink(&home, &link).unwrap();
            assert!(exposes_home(&link, home_ref), "a symlink to home");
        }
        assert!(allow_root(Path::new("/"), true).is_ok(), "Full may browse it");
        assert_eq!(allow_root(Path::new("/"), false).unwrap_err(), HOME_ROOT_REFUSED);
        // Round 23: PandaCode's app data folder, a folder holding it, or one inside it.
        let data = home.join("Library/Application Support/PandaCode");
        std::fs::create_dir_all(data.join("attachments/s1")).unwrap();
        let data_ref = Some(data.as_path());
        assert!(touches_app_data(&data, data_ref));
        assert!(touches_app_data(&home.join("Library"), data_ref), "a folder that holds it");
        assert!(touches_app_data(&data.join("attachments/s1"), data_ref), "a folder inside it");
        assert!(touches_app_data(&data.join("attachments/../attachments"), data_ref), "spelled with `..`");
        assert!(!touches_app_data(&home.join("code/app"), data_ref));
        assert!(!touches_app_data(&home.join("Library/Application Support/PandaCodeX"), data_ref), "a sibling whose name starts with it");
        assert!(!touches_app_data(&data, None), "no data folder known");
        #[cfg(unix)]
        {
            let link = dir.join("link-to-data");
            std::os::unix::fs::symlink(&data, &link).unwrap();
            assert!(touches_app_data(&link, data_ref), "a symlink to it");
        }
        let source = include_str!("files.rs");
        let allow = &source[source.find("pub(crate) fn allow_root(").unwrap()..];
        assert!(allow[..allow.find("\n}\n").unwrap()].contains("touches_app_data(root, crate::secret_store::dir())"));
        std::fs::remove_dir_all(&dir).unwrap();
        // Every phone read path checks the root before reading.
        let source = include_str!("files.rs");
        for method in ["impl Run for List", "impl Run for Read", "impl Run for Search", "impl Run for Grep", "pub(crate) fn checked_image_data_url("] {
            let body = &source[source.find(method).unwrap()..];
            let body = &body[..body.find("\n}\n").unwrap()];
            assert!(body.contains("allow_root(&root, full)?") || body.contains("allow_root(root, device_has_full)?"), "{method}");
        }
        let host = include_str!("../host.rs");
        let diff = &host[host.find("Call::Diff { session_id, path, staged } =>").unwrap()..];
        assert!(diff[..diff.find("Call::BotsList").unwrap()].contains("allow_root(&root, full)?"), "task.diff");
        let git = include_str!("git.rs");
        let turn = &git[git.find("impl Run for TurnDiff").unwrap()..];
        assert!(turn[..turn.find("\n}\n").unwrap()].contains("allow_root(root, full)?"), "turn.diff");
    }

    #[cfg(unix)]
    #[test]
    fn protected_directory_identity_matches_an_alias_ancestor() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-identity-{}", uuid::Uuid::new_v4()));
        let home = dir.join("home");
        let alias = home.join("mounted");
        std::fs::create_dir_all(home.join("normal")).unwrap();
        let pin = |path: &Path| pin_directory(if path == alias { &home } else { path });
        assert!(directory_in_ancestors(&home, &alias, false, pin));
        assert!(directory_in_ancestors(&home, &alias.join("nested"), false, pin));
        assert!(!directory_in_ancestors(&home, &home.join("normal"), false, pin));
        assert!(directory_in_ancestors(&home, &home.join("normal"), true, pin));
        assert!(!directory_in_ancestors(&home, &dir, true, pin));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn remote_child_reads_refuse_nested_protected_directory_identities() {
        use std::fs;

        let dir = std::env::temp_dir().join(format!("pandacode-child-identity-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let home = dir.join("home");
        let root = home.join("checkout");
        let data = home.join("app-data");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::create_dir_all(data.join("attachments/session")).unwrap();
        fs::write(root.join("nested/plain.txt"), "needle").unwrap();
        fs::write(data.join("state.txt"), "needle").unwrap();
        fs::write(data.join("attachments/session/message.txt"), "needle").unwrap();
        fs::write(data.join("attachments/session/picture.png"), tiny_png()).unwrap();
        std::os::unix::fs::symlink("nested/state/state.txt", root.join("alias.txt")).unwrap();

        with_file_root_identities(Some(&home), Some(&data), || {
            // Moving the directories gives a new spelling for the same dev/inode without
            // requiring Linux mount privileges. No symlink or hard link is involved.
            fs::rename(data.join("attachments"), root.join("nested/media")).unwrap();
            fs::rename(&data, root.join("nested/state")).unwrap();
            assert_eq!(read_text_checked(&root, "nested/plain.txt", false).unwrap(), "needle");
            for path in ["nested/state/state.txt", "nested/media/session/message.txt", "alias.txt"] {
                assert_eq!(read_text_checked(&root, path, false).unwrap_err(), APP_DATA_ROOT_REFUSED);
                assert_eq!(allow_file_name(&root, path, false).unwrap_err(), APP_DATA_ROOT_REFUSED);
            }
            assert_eq!(
                image_data_url_checked(&root, "nested/media/session/picture.png", false).unwrap_err(),
                APP_DATA_ROOT_REFUSED,
            );
            let found = crate::workspace::search_text_for_phone(&root, "needle", true, false, false, |_| true).unwrap();
            let paths: Vec<_> = found.files.iter().map(|file| file.path.as_str()).collect();
            assert_eq!(paths, ["nested/plain.txt"]);
        });
        assert_eq!(read_text_checked(&root, "nested/state/state.txt", true).unwrap(), "needle");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn secret_files_are_recognised_by_name() {
        for name in [".env", ".ENV", ".env.local", ".env.production", "server.pem", "tls.key", "id_rsa", "id_rsa.pub", "id_ed25519", ".npmrc", ".netrc", ".pypirc", "credentials.json", "credentials-prod.json", "cert.p12", "release.keystore", ".envrc", ".dev.vars", "credentials", ".git-credentials", ".pgpass", "prod.tfvars", ".htpasswd", "release.jks", "kubeconfig"] {
            assert!(is_secret_name(name), "{name}");
        }
        for path in [".aws/credentials", ".aws/config", "home/.AWS/config", "home/.kube/config", ".docker/config.json", "infra/prod.tfvars", ".envrc", "gcloud/application_default_credentials.json", "deploy/gcp-credentials.json", "keys/service-account.json", "service-account-prod.json"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["src/config", "app/config.json", ".kube/settings", "docker/config.json", "aws/config", "src/credentials.ts", "service.json"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        for name in ["env.ts", "README.md", "keys.ts", "key.rs", "credentials.ts", "my.pem.txt", "package.json"] {
            assert!(!is_secret_name(name), "{name}");
        }
        for name in ["id_ecdsa", "id_ecdsa.pub", "id_dsa", "ID_DSA", "cert.pfx", "terraform.tfstate", "terraform.tfstate.backup", ".yarnrc.yml"] {
            assert!(is_secret_name(name), "{name}");
        }
        for path in [".ssh/known_hosts", "home/.ssh/config", "x/.SSH/keys/deploy", ".config/gh/hosts.yml", "gh/hosts.yml"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["ssh/config", "docs/ssh.md", "gh/config.yml", "hosts.yml", "my.ssh/readme", "terraform.tf", ".yarnrc.example"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        // Round 8: GnuPG homes, Vault/S3/Boto tokens, tool auth files and VPN profiles.
        for path in [".gnupg/private-keys-v1.d/x.key", "home/.GnuPG/pubring.kbx", ".vault-token", "home/.s3cfg", ".boto", ".codex/auth.json", "vpn/office.ovpn", "VPN/Office.OVPN"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["gnupg/readme.md", "src/auth.json.ts", "docs/ovpn.md"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        // Round 11: MCP configs, Claude's local settings and secrets.* files.
        for path in [".mcp.json", "app/.MCP.json", ".claude/settings.local.json", "x/.Claude/Settings.Local.json", "secrets.json", "config/secrets.yaml", "secrets.toml", "Secrets.yml"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["mcp.json", ".claude/settings.json", "claude/settings.local.json", "src/secrets.rs.md/readme", "secret.json", "docs/secrets"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        // Round 12: stage env files and service-account keys.
        for path in ["prod.env", "config/Staging.ENV", "serviceAccountKey.json", "app/firebase-adminsdk-x1y2z.json", "my-app-service-account.json", "gcp-service-account-key.json"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["env.md", "src/env.ts", "prod.env.example.md/readme", "serviceAccount.md", "firebase.json", "service.json"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        // Round 16: PandaConnect's own files, dot-credentials, signing keys and tool logins.
        for path in ["connect-secrets.json", "app/Connect-Grants.json", ".claude/.credentials.json", ".credentials.json", "credentials.toml", ".cargo/credentials.toml", "AuthKey_ABC123.p8", "server.ppk", "backup.tar.gpg", ".terraformrc", ".pypirc"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["connect.json", "grants.json", "credentials.md", "src/p8.rs", "gpg.md", "terraformrc.md"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        // Round 17: MCP configs under other names, Claude's user config and shell histories.
        for path in [".cursor/mcp.json", "app/.Cursor/MCP.json", ".vscode/mcp.json", ".roo/mcp.json", ".gemini/settings.json", "home/.codex/config.toml", ".claude.json", "home/.Claude.json", ".zsh_history", ".bash_history", ".python_history"] {
            assert!(is_secret_path(Path::new(path)), "{path}");
        }
        for path in ["cursor/mcp.json", ".vscode/settings.json", ".gemini/config.json", ".codex/readme.md", "codex/config.toml", "claude.json", "zsh_history.md", "docs/history"] {
            assert!(!is_secret_path(Path::new(path)), "{path}");
        }
        assert!(glob_match("a*b*c", "axxbyyc") && !glob_match("a*b*c", "axxc") && glob_match("*", "") && !glob_match("ab", "abc"));
        assert_eq!(FULL_PROBE, "terminal.open");
        assert_eq!(super::super::find(FULL_PROBE).unwrap().access, Access::Full);
    }

    #[test]
    fn files_write_needs_full_access_for_remote_tasks() {
        // A Full-scope phone with the host switch off must not plant hooks that run as the user.
        let source = include_str!("files.rs");
        let body = &source[source.find("impl Run for Write").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let gate = body.find("require_full_access_to(ctx.full_access, super::terminal::EDIT_FILES)?").expect("files.write checks Full access");
        assert!(gate < body.find("write_text").unwrap(), "checked before writing");
        assert_eq!(super::super::terminal::require_full_access_to(false, super::super::terminal::EDIT_FILES).unwrap_err(), "Turn on Full access for remote tasks on this computer to edit files.");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn secret_files_need_full_access_even_through_a_symlink() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-secret-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join(".env"), "TOKEN=x").unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join(".env"), dir.join("src/config.txt")).unwrap();
        assert_eq!(read_text_checked(&dir, ".env", false).unwrap_err(), SECRET_REFUSED);
        assert!(read_text_checked(&dir, ".env", true).is_ok());
        assert!(read_text_checked(&dir, "src/main.rs", false).is_ok());
        #[cfg(unix)]
        assert_eq!(read_text_checked(&dir, "src/config.txt", false).unwrap_err(), SECRET_REFUSED);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Round 12: a hard link to a file outside the project (say `~/.ssh/id_rsa`) carries no
    /// secret name and no symlink, so remote reads and writes refuse any linked file.
    #[cfg(unix)]
    #[test]
    fn hard_linked_files_are_refused_for_reads_and_writes() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-hardlink-{}", uuid::Uuid::new_v4().simple()));
        let outside = std::env::temp_dir().join(format!("pandacode-files-outside-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
        std::fs::hard_link(outside.join("id_rsa"), dir.join("notes.txt")).unwrap();
        std::fs::write(dir.join("plain.txt"), "hello").unwrap();
        std::os::unix::fs::symlink(dir.join("notes.txt"), dir.join("via-link.txt")).unwrap();
        // The readers compare canonical paths (macOS temp dirs sit behind /var -> /private/var).
        let dir = dir.canonicalize().unwrap();
        assert_eq!(read_text_checked(&dir, "notes.txt", true).unwrap_err(), HARD_LINK_REFUSED);
        assert_eq!(read_text_checked(&dir, "via-link.txt", true).unwrap_err(), HARD_LINK_REFUSED, "a symlink to a linked file too");
        assert_eq!(read_text_checked(&dir, "plain.txt", true).unwrap(), "hello");
        let hash = content_hash("PRIVATE KEY");
        assert_eq!(write_text(&dir, "notes.txt", "changed", &hash, true).unwrap_err(), HARD_LINK_REFUSED);
        assert_eq!(std::fs::read_to_string(outside.join("id_rsa")).unwrap(), "PRIVATE KEY", "nothing written");
        write_text(&dir, "plain.txt", "changed", &content_hash("hello"), true).unwrap();
        let source = include_str!("files.rs");
        // files.grep: a hard link named notes.txt pointing outside the project is never returned.
        let found =
            crate::workspace::search_text_for_phone(&dir, "PRIVATE", true, false, false, |rel| {
                grep_path_allowed(rel, true)
            })
            .unwrap();
        assert!(found.files.iter().all(|file| file.path != "notes.txt" && file.path != "via-link.txt"), "{:?}", found.files.iter().map(|f| &f.path).collect::<Vec<_>>());
        let grep = &source[source.find("impl Run for Grep").unwrap()..];
        assert!(grep[..grep.find("\n}\n").unwrap()].contains("search_text_for_phone("), "files.grep searches as a phone");
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[test]
    fn grep_pre_read_filter_rejects_secrets_and_git_before_reading() {
        let dir = std::env::temp_dir().join(format!(
            "pandacode-files-grep-filter-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join(".env"), "API_TOKEN=needle\n").unwrap();
        std::fs::write(dir.join(".git/config"), "needle\n").unwrap();
        std::fs::write(dir.join("src/ok.txt"), "needle\n").unwrap();
        let root = dir.canonicalize().unwrap();

        let view_found =
            crate::workspace::search_text_for_phone(&root, "needle", true, false, false, |rel| {
                grep_path_allowed(rel, false)
            })
            .unwrap();
        let view_paths: Vec<_> = view_found.files.into_iter().map(|f| f.path).collect();
        assert_eq!(view_paths, ["src/ok.txt"]);

        let full_found =
            crate::workspace::search_text_for_phone(&root, "needle", true, false, false, |rel| {
                grep_path_allowed(rel, true)
            })
            .unwrap();
        let full_paths: Vec<_> = full_found.files.into_iter().map(|f| f.path).collect();
        assert_eq!(full_paths, [".env", "src/ok.txt"]);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn targets_need_a_project_or_task_and_prefer_the_task() {
        assert_eq!(target_param(&json!({"projectId": "p1"})).unwrap(), Target::Project("p1".into()));
        assert_eq!(target_param(&json!({"projectId": "p1", "sessionId": "s1"})).unwrap(), Target::Task("s1".into()));
        assert!(target_param(&json!({})).is_err());
        assert!(target_param(&json!({"projectId": "has space"})).is_err());
        assert!(target_param(&json!({"sessionId": 4})).is_err());
    }

    #[test]
    fn paths_never_leave_the_root_or_enter_git() {
        for path in ["../etc/passwd", "/etc/passwd", "src/../../x", ".git/config", "a/.git/HEAD", ""] {
            assert!(parse("files.read", json!({"projectId": "p", "path": path})).is_err(), "{path}");
            assert!(parse("files.list", json!({"projectId": "p", "path": path})).is_err(), "{path}");
        }
        assert!(parse("files.read", json!({"projectId": "p"})).is_err(), "read needs a path");
        assert!(parse("files.list", json!({"projectId": "p"})).is_ok(), "list defaults to the root");
        assert!(parse("files.read", json!({"projectId": "p", "path": "src/main.rs", "offset": 10})).is_ok());
        assert!(parse("files.read", json!({"projectId": "p", "path": "a", "offset": -1})).is_err());
        assert!(parse("files.image", json!({"projectId": "p", "path": "notes.txt"})).is_err());
        assert!(parse("files.image", json!({"projectId": "p", "path": "logo.PNG"})).is_ok());
    }

    #[test]
    fn queries_are_bounded() {
        assert!(parse("files.search", json!({"projectId": "p", "query": ""})).is_err());
        assert!(parse("files.search", json!({"projectId": "p", "query": "x".repeat(513)})).is_err());
        assert!(parse("files.grep", json!({"projectId": "p", "query": "a\0b"})).is_err());
        assert!(parse("files.grep", json!({"projectId": "p", "query": "todo", "regex": "yes"})).is_err());
        assert!(parse("files.grep", json!({"projectId": "p", "query": "todo", "matchCase": true})).is_ok());
    }

    #[test]
    fn text_pages_cover_the_file_on_line_and_char_boundaries() {
        let text = "é line\n".repeat(40_000);
        let mut offset = 0;
        let mut joined = String::new();
        loop {
            let page = text_page(&text, offset, READ_CHUNK).unwrap();
            assert!(page.to_string().len() <= PAGE_BUDGET);
            let chunk = page["text"].as_str().unwrap();
            assert!(chunk.ends_with('\n'));
            joined.push_str(chunk);
            offset += chunk.len();
            if page["done"] == true {
                break;
            }
        }
        assert_eq!(joined, text);
        assert!(text_page(&text, 1, READ_CHUNK).is_err(), "inside é");
        assert!(text_page(&text, text.len() + 1, READ_CHUNK).is_err());
    }

    #[test]
    fn escaped_text_still_fits_the_budget() {
        let text = "\u{1}".repeat(READ_CHUNK * 2);
        let page = text_page(&text, 0, READ_CHUNK).unwrap();
        assert!(page.to_string().len() <= PAGE_BUDGET);
        assert_eq!(page["done"], false);
    }

    #[test]
    fn data_pages_split_on_base64_quads() {
        let data = "QUJD".repeat(DATA_CHUNK / 2);
        let first = data_page("image/png", &data, 0).unwrap();
        assert_eq!(first["data"].as_str().unwrap().len(), DATA_CHUNK);
        assert_eq!(first["done"], false);
        let last = data_page("image/png", &data, DATA_CHUNK).unwrap();
        assert_eq!(last["done"], true);
        assert!(data_page("image/png", &data, 3).is_err());
        assert_eq!(split_data_url("data:image/png;base64,QUJD").unwrap(), ("image/png", "QUJD"));
        assert!(split_data_url("https://x").is_err());
    }

    #[test]
    fn reads_and_lists_through_the_desktop_guards() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.txt"), "hello\n").unwrap();
        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
        std::fs::write(dir.join("big.txt"), "x".repeat(200 * 1024)).unwrap();
        let root = dir.canonicalize().unwrap();
        let entries = crate::workspace::list_files(&root, None).unwrap();
        assert_eq!(entries[0].name, "src", "folders first");
        let error = crate::workspace::read_file(&root, "bin.dat".into()).unwrap_err();
        assert_eq!(unreadable("bin.dat", &error).unwrap()["kind"], "binary");
        let error = crate::workspace::read_file(&root, "big.txt".into()).unwrap_err();
        assert_eq!(unreadable("big.txt", &error).unwrap()["kind"], "tooLarge");
        assert!(unreadable("x", "No such file").is_none());
        #[cfg(unix)]
        {
            let outside = std::env::temp_dir().join(format!("pandacode-outside-{}", uuid::Uuid::new_v4()));
            std::fs::write(&outside, "secret").unwrap();
            std::os::unix::fs::symlink(&outside, root.join("escape.txt")).unwrap();
            assert!(crate::workspace::read_file(&root, "escape.txt".into()).is_err(), "a link out of the root is refused");
            assert!(!crate::workspace::list_files(&root, None).unwrap().iter().any(|e| e.name == "escape.txt"));
            let _ = std::fs::remove_file(outside);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_into_git_are_refused() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join(".git/config"), "[remote] url=secret").unwrap();
        std::fs::write(dir.join("src/a.txt"), "ok").unwrap();
        let root = dir.canonicalize().unwrap();
        std::os::unix::fs::symlink(root.join(".git/config"), root.join("config.txt")).unwrap();
        std::os::unix::fs::symlink(root.join(".git"), root.join("g")).unwrap();
        std::os::unix::fs::symlink(root.join("src/a.txt"), root.join("alias.txt")).unwrap();
        assert!(into_git(&root, "config.txt"));
        assert!(into_git(&root, "g"));
        assert!(into_git(&root, "g/config"));
        assert!(outside_git(&root, "g/config").is_err());
        assert!(!into_git(&root, "alias.txt"));
        assert!(!into_git(&root, "src/a.txt"));
        assert!(!into_git(&root, "missing.txt"), "unresolvable paths are left to the readers");
        assert!(outside_git(&root, "src/a.txt").is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grep_results_are_bounded() {
        let files: Vec<Value> = (0..5).map(|i| json!({"path": format!("f{i}"), "matches": (0..10).map(|line| json!({"line": line, "text": "x", "ranges": [[0, 1]]})).collect::<Vec<_>>()})).collect();
        let bounded = bound_grep(json!({"files": files, "truncated": false}), 3, 25);
        let files = bounded["files"].as_array().unwrap();
        assert_eq!(files.len(), 3);
        assert_eq!(files[2]["matches"].as_array().unwrap().len(), 5);
        assert_eq!(bounded["truncated"], true);
    }

    #[test]
    fn write_params_are_checked() {
        let hash = content_hash("x");
        let ok = json!({"projectId": "p", "path": "src/a.txt", "text": "", "baseHash": hash});
        assert!(parse("files.write", ok.clone()).is_ok(), "empty text is fine");
        let with = |key: &str, value: Value| {
            let mut p = ok.clone();
            p[key] = value;
            parse("files.write", p)
        };
        for path in ["../x", ".git/config", "/etc/hosts", ""] {
            assert!(with("path", json!(path)).is_err(), "{path}");
        }
        assert!(with("text", json!("a\0b")).is_err());
        assert!(with("text", json!("x".repeat(WRITE_LIMIT + 1))).is_err());
        assert!(with("text", json!(4)).is_err());
        assert!(with("baseHash", json!("abc")).is_err());
        assert!(with("baseHash", json!(hash.to_uppercase())).is_err());
        assert!(with("baseHash", Value::Null).is_err());
        assert!(parse("files.write", json!({"path": "a", "text": "", "baseHash": hash})).is_err(), "needs a target");
        assert_eq!(content_hash("hello"), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn phone_save_preserves_desktop_changes_during_staging() {
        let dir =
            std::env::temp_dir().join(format!("pandacode-write-race-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let target = root.join("note.txt");
        for replace in [false, true] {
            std::fs::write(&target, "base").unwrap();
            let error =
                write_text_with_hook(&root, "note.txt", "phone", &content_hash("base"), true, || {
                    if replace {
                        let desktop = root.join("desktop.tmp");
                        std::fs::write(&desktop, "desktop").unwrap();
                        std::fs::rename(desktop, &target).unwrap();
                    } else {
                        std::fs::write(&target, "desktop").unwrap();
                    }
                })
                .unwrap_err();
            assert_eq!(error, WRITE_CONFLICT);
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "desktop");
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn phone_save_conflicts_when_parent_directory_moves_during_staging() {
        for mode in ["missing", "replaced", "symlinked"] {
            let base = std::env::temp_dir().join(format!(
                "pandacode-write-parent-move-{mode}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            let root = base.join("checkout");
            let outside = base.join("outside");
            std::fs::create_dir_all(root.join("nested")).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            let root = root.canonicalize().unwrap();
            let outside = outside.canonicalize().unwrap();

            std::fs::write(root.join("nested/note.txt"), "base").unwrap();
            let moved = outside.join("moved-nested");

            let error = write_text_with_hook(
                &root,
                "nested/note.txt",
                "phone",
                &content_hash("base"),
                true,
                || {
                    std::fs::rename(root.join("nested"), &moved).unwrap();
                    match mode {
                        "missing" => {}
                        "replaced" => {
                            std::fs::create_dir_all(root.join("nested")).unwrap();
                            std::fs::write(root.join("nested/note.txt"), "replacement").unwrap();
                        }
                        "symlinked" => {
                            std::os::unix::fs::symlink(&moved, root.join("nested")).unwrap();
                        }
                        _ => unreachable!(),
                    }
                },
            )
            .unwrap_err();

            assert_eq!(error, WRITE_CONFLICT, "{mode}");
            assert_eq!(
                std::fs::read_to_string(moved.join("note.txt")).unwrap(),
                "base",
                "{mode}: moved-away file must retain original content"
            );
            let moved_entries: Vec<_> = std::fs::read_dir(&moved)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(
                moved_entries,
                ["note.txt"],
                "{mode}: no stray .pandacode-*.tmp file should remain in moved directory"
            );
            if mode == "replaced" {
                assert_eq!(
                    std::fs::read_to_string(root.join("nested/note.txt")).unwrap(),
                    "replacement"
                );
                let live_entries: Vec<_> = std::fs::read_dir(root.join("nested"))
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                assert_eq!(live_entries, ["note.txt"]);
            }
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn writes_need_the_current_hash_and_a_text_file() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-write-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("src/a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
        std::fs::write(dir.join("big.txt"), "x".repeat(200 * 1024)).unwrap();
        std::fs::write(dir.join(".git/config"), "[core]").unwrap();
        let root = dir.canonicalize().unwrap();
        let page = read_page(&root, "src/a.txt".into(), 0, false).unwrap();
        let base = page["hash"].as_str().unwrap().to_owned();
        assert_eq!(base, content_hash("one\n"));
        let saved = write_text(&root, "src/a.txt", "two\n", &base, true).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("src/a.txt")).unwrap(), "two\n");
        assert_eq!(saved["hash"], content_hash("two\n"));
        assert_eq!(write_text(&root, "src/a.txt", "three\n", &base, true).unwrap_err(), WRITE_CONFLICT, "a stale base is a conflict");
        // Round 7: the same save retried after its reply was lost succeeds instead of conflicting.
        let retried = write_text(&root, "src/a.txt", "two\n", &base, true).unwrap();
        assert_eq!(retried, saved, "a retry answers as the save that landed");
        assert_eq!(std::fs::read_to_string(root.join("src/a.txt")).unwrap(), "two\n");
        assert!(write_text(&root, "bin.dat", "x", &content_hash(""), true).unwrap_err().contains("text"));
        assert!(write_text(&root, "big.txt", "x", &content_hash(""), true).unwrap_err().contains("large"));
        assert!(write_text(&root, "missing.txt", "x", &content_hash(""), true).is_err(), "only existing files");
        assert!(!std::fs::read_dir(root.join("src")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(".git/config"), root.join("config.txt")).unwrap();
            assert!(write_text(&root, "config.txt", "x", &content_hash("[core]"), true).is_err(), "a link into .git");
            let outside = std::env::temp_dir().join(format!("pandacode-write-outside-{}", uuid::Uuid::new_v4().simple()));
            std::fs::write(&outside, "keep").unwrap();
            std::os::unix::fs::symlink(&outside, root.join("escape.txt")).unwrap();
            assert!(write_text(&root, "escape.txt", "x", &content_hash("keep"), true).is_err(), "a link out of the root");
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
            std::fs::write(root.join(".env"), "TOKEN=x").unwrap();
            assert_eq!(write_text(&root, ".env", "x", &content_hash("TOKEN=x"), false).unwrap_err(), SECRET_REFUSED);
            let _ = std::fs::remove_file(outside);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn home_is_shortened() {
        if let Ok(home) = std::env::var("HOME") {
            assert_eq!(display_path(&format!("{home}/code/app")), "~/code/app");
            assert_eq!(display_path(&home), "~");
            assert_eq!(display_path(&format!("{home}x/app")), "app", "a sibling of home is outside it");
        }
        // Round 20: outside the home folder only the folder's name goes to the phone.
        assert_eq!(display_path("/Volumes/Work Disk/clients/acme"), "acme");
        assert_eq!(display_path("/opt/src/app/"), "app");
        assert_eq!(display_path("/"), "");
    }

    /// Round 15: `task.workspaceImage` (host.rs) and `files.image` both read through
    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgba8(1, 1)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// `checked_image_data_url`, so a symlinked secret, a symlink into `.git` and a hard link
    /// are refused before any bytes are read.
    #[cfg(unix)]
    #[test]
    fn workspace_images_refuse_secrets_git_and_hard_links() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-image-{}", uuid::Uuid::new_v4().simple()));
        let outside = std::env::temp_dir().join(format!("pandacode-files-image-out-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(dir.join(".env"), "TOKEN=secret").unwrap();
        std::fs::write(dir.join(".git/config"), "[remote]").unwrap();
        std::fs::write(dir.join("plain.png"), tiny_png()).unwrap();
        std::fs::write(dir.join("spoof.png"), "not-a-png").unwrap();
        std::fs::write(dir.join("vector.svg"), "<svg/>").unwrap();
        std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
        std::os::unix::fs::symlink(".env", dir.join("logo.png")).unwrap();
        std::os::unix::fs::symlink(".git/config", dir.join("git.png")).unwrap();
        std::fs::hard_link(outside.join("id_rsa"), dir.join("key.png")).unwrap();
        let dir = dir.canonicalize().unwrap();
        assert_eq!(checked_image_data_url(&dir, "logo.png", false).unwrap_err(), SECRET_REFUSED);
        assert_eq!(checked_image_data_url(&dir, "git.png", true).unwrap_err(), "That file is not available.");
        assert_eq!(checked_image_data_url(&dir, "key.png", true).unwrap_err(), HARD_LINK_REFUSED);
        assert!(checked_image_data_url(&dir, "spoof.png", false).is_err());
        assert!(checked_image_data_url(&dir, "vector.svg", false).is_err());
        assert!(checked_image_data_url(&dir, "plain.png", false).unwrap().starts_with("data:image/png;base64,"));
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(outside);
    }

    /// Round 15: every remote `image_data_url` read goes through the gated helper.
    #[test]
    fn remote_image_reads_go_through_the_checked_helper() {
        fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/remote"), &mut files);
        assert!(files.len() > 5, "found the remote sources");
        let helper = "pub(crate) fn checked_image_data_url(";
        let needle = ["image", "_data_url("].concat();
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            let source = source.split("#[cfg(test)]\nmod tests").next().unwrap();
            for (at, _) in source.match_indices(&needle) {
                let allowed = source[..at].ends_with("checked_") || source[..at].rfind(helper).is_some_and(|start| !source[start..at].contains("\n}\n"));
                assert!(allowed, "{}: image_data_url must go through checked_image_data_url", file.display());
            }
        }
        let host = include_str!("../host.rs");
        let arm = &host[host.find("Call::WorkspaceImage { session_id, path, variant, offset } =>").unwrap()..];
        assert!(arm[..arm.find("\n        }\n").unwrap()].contains("checked_image_data_url(&root, &path, full)"), "task.workspaceImage uses the helper");
    }
    /// Connect reads confine like Design (pinned root, no-follow opens) but accept a network
    /// or FUSE checkout; writes keep the local-mount rule.
    #[cfg(unix)]
    #[test]
    fn reads_accept_network_mounts_but_writes_keep_the_local_rule() {
        let dir = std::env::temp_dir().join(format!(
            "pandacode-files-remote-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.txt"), "one\n").unwrap();
        let root = dir.canonicalize().unwrap();
        crate::tool_images::with_simulated_remote_mounts(|| {
            let page = read_page(&root, "src/a.txt".into(), 0, false).unwrap();
            assert_eq!(
                read_text_checked(&root, "src/a.txt", false).unwrap(),
                "one\n"
            );
            let base = page["hash"].as_str().unwrap().to_owned();
            assert!(write_text(&root, "src/a.txt", "two\n", &base, true).is_err());
        });
        assert_eq!(
            std::fs::read_to_string(root.join("src/a.txt")).unwrap(),
            "one\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    /// Round 16: `files.read`, `files.image` (and `task.workspaceImage`) open the resolved target
    /// once and check the handle, so the reply comes from the file the checks saw.
    #[cfg(unix)]
    #[test]
    fn reads_come_from_one_checked_handle() {
        let dir = std::env::temp_dir().join(format!("pandacode-files-handle-{}", uuid::Uuid::new_v4().simple()));
        let outside = std::env::temp_dir().join(format!("pandacode-files-handle-out-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let png = tiny_png();
        std::fs::write(dir.join("src/a.txt"), "hello\n").unwrap();
        std::fs::write(dir.join("logo.png"), &png).unwrap();
        std::fs::write(dir.join("bin.dat"), [0u8, 1, 2]).unwrap();
        std::fs::write(dir.join("latin1.txt"), [0xffu8, 0xfe]).unwrap();
        std::fs::write(dir.join("big.txt"), "x".repeat(200 * 1024)).unwrap();
        std::fs::write(dir.join(".env"), "TOKEN=1").unwrap();
        std::fs::write(dir.join(".git/config"), "[core]").unwrap();
        std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
        std::fs::write(outside.join("pic.png"), "outside").unwrap();
        std::fs::hard_link(outside.join("id_rsa"), dir.join("linked.txt")).unwrap();
        std::os::unix::fs::symlink(outside.join("id_rsa"), dir.join("escape.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("out")).unwrap();
        std::os::unix::fs::symlink("src/a.txt", dir.join("inside.txt")).unwrap();
        std::os::unix::fs::symlink(".env", dir.join("env.txt")).unwrap();
        std::os::unix::fs::symlink(".git/config", dir.join("git.txt")).unwrap();
        let root = dir.canonicalize().unwrap();
        assert_eq!(read_text_checked(&root, "src/a.txt", false).unwrap(), "hello\n");
        assert_eq!(read_text_checked(&root, "inside.txt", false).unwrap(), "hello\n", "an in-project link still reads");
        assert_eq!(read_text_checked(&root, "escape.txt", true).unwrap_err(), "Symlink points outside the project");
        assert_eq!(read_text_checked(&root, "out/id_rsa", true).unwrap_err(), "Symlink points outside the project", "a linked folder");
        assert_eq!(read_text_checked(&root, "linked.txt", true).unwrap_err(), HARD_LINK_REFUSED);
        assert_eq!(read_text_checked(&root, "env.txt", false).unwrap_err(), SECRET_REFUSED, "rechecked on the resolved target");
        assert_eq!(read_text_checked(&root, "env.txt", true).unwrap(), "TOKEN=1");
        assert_eq!(read_text_checked(&root, "git.txt", true).unwrap_err(), "That file is not available.");
        assert_eq!(read_text_checked(&root, "src", true).unwrap_err(), TEXT_NOT_REGULAR);
        assert_eq!(read_text_checked(&root, "big.txt", true).unwrap_err(), TEXT_TOO_LARGE);
        assert_eq!(unreadable("bin.dat", &read_text_checked(&root, "bin.dat", true).unwrap_err()).unwrap()["kind"], "binary");
        assert_eq!(unreadable("latin1.txt", &read_text_checked(&root, "latin1.txt", true).unwrap_err()).unwrap()["kind"], "binary");
        assert!(read_text_checked(&root, "missing.txt", true).is_err());
        let page = read_page(&root, "src/a.txt".into(), 0, false).unwrap();
        assert_eq!((page["text"].as_str(), page["hash"].as_str()), (Some("hello\n"), Some(content_hash("hello\n").as_str())));
        assert_eq!(read_page(&root, "big.txt".into(), 0, true).unwrap()["kind"], "tooLarge", "reply shapes unchanged");
        let url = image_data_url_checked(&root, "logo.png", false).unwrap();
        assert_eq!(
            url,
            format!(
                "data:image/png;base64,{}",
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png)
            )
        );
        assert_eq!(
            image_data_url_checked(&root, "out/pic.png", true).unwrap_err(),
            "Symlink points outside the project"
        );
        assert_eq!(
            image_data_url_checked(&root, "src/a.txt", true).unwrap_err(),
            "Only PNG, JPEG, GIF and WebP images can be shown"
        );
        // The handle check itself: a FIFO is refused before it is opened, and a file whose inode
        // differs from the one checked (a swap between check and open) is refused.
        let fifo = root.join("pipe.png");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        assert_eq!(image_data_url_checked(&root, "pipe.png", true).unwrap_err(), IMAGE_UNAVAILABLE);
        let a = std::fs::metadata(root.join("src/a.txt")).unwrap();
        let b = std::fs::metadata(root.join("logo.png")).unwrap();
        use crate::tool_images::same_directory_identity;
        assert!(same_directory_identity(&a, &a) && !same_directory_identity(&a, &b));
        assert!(open_no_follow(&root.join("escape.txt")).is_err(), "the final component is never followed");
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[cfg(unix)]
    #[test]
    fn pinned_opens_reject_intermediate_symlinks_and_hard_links_while_serving_nested_files() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "pandacode-files-pinned-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let outside = std::env::temp_dir().join(format!(
            "pandacode-files-pinned-out-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(dir.join("nested/sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let png = tiny_png();
        std::fs::write(dir.join("nested/sub/note.txt"), "initial\n").unwrap();
        std::fs::set_permissions(
            dir.join("nested/sub/note.txt"),
            std::fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        std::fs::write(dir.join("nested/sub/pic.png"), &png).unwrap();
        std::fs::write(outside.join("secret.txt"), "top-secret").unwrap();
        std::fs::write(outside.join("secret.png"), &png).unwrap();

        // Hard link to an outside file (both text and image) and a symlink to that hard link.
        std::fs::hard_link(outside.join("secret.txt"), dir.join("nested/hard.txt")).unwrap();
        std::fs::hard_link(outside.join("secret.png"), dir.join("nested/hard.png")).unwrap();
        std::os::unix::fs::symlink("nested/hard.txt", dir.join("hard-alias.txt")).unwrap();

        // Intermediate directory symlinks: one pointing inside the project, one pointing outside.
        std::os::unix::fs::symlink("nested/sub", dir.join("link-sub")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link-out")).unwrap();
        std::os::unix::fs::symlink("link-sub/note.txt", dir.join("via-link-sub.txt")).unwrap();

        let root = dir.canonicalize().unwrap();

        // Pinned reads and writes on normal nested files succeed and preserve permissions.
        assert_eq!(
            read_text_checked(&root, "nested/sub/note.txt", false).unwrap(),
            "initial\n"
        );
        let url = image_data_url_checked(&root, "nested/sub/pic.png", false).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        let saved = write_text(
            &root,
            "nested/sub/note.txt",
            "updated\n",
            &content_hash("initial\n"),
            true,
        )
        .unwrap();
        assert_eq!(saved["hash"], content_hash("updated\n"));
        assert_eq!(
            std::fs::read_to_string(root.join("nested/sub/note.txt")).unwrap(),
            "updated\n"
        );
        assert_eq!(
            std::fs::metadata(root.join("nested/sub/note.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o640,
            "pinned atomic write preserves file mode"
        );

        // Hard links are rejected on text read, image read, symlink-to-hardlink, and write.
        assert_eq!(
            read_text_checked(&root, "nested/hard.txt", true).unwrap_err(),
            HARD_LINK_REFUSED
        );
        assert_eq!(
            read_text_checked(&root, "hard-alias.txt", true).unwrap_err(),
            HARD_LINK_REFUSED
        );
        assert_eq!(
            image_data_url_checked(&root, "nested/hard.png", true).unwrap_err(),
            HARD_LINK_REFUSED
        );
        assert_eq!(
            write_text(
                &root,
                "nested/hard.txt",
                "overwrite",
                &content_hash("top-secret"),
                true,
            )
            .unwrap_err(),
            HARD_LINK_REFUSED
        );

        // Intermediate directory symlinks are rejected even when pointing inside the project.
        assert!(read_text_checked(&root, "link-sub/note.txt", true).is_err());
        assert!(image_data_url_checked(&root, "link-sub/pic.png", true).is_err());
        assert!(read_text_checked(&root, "via-link-sub.txt", true).is_err());
        assert!(write_text(
            &root,
            "link-sub/note.txt",
            "overwrite",
            &content_hash("updated\n"),
            true,
        )
        .is_err());

        // Intermediate directory symlink pointing outside the project is rejected.
        assert_eq!(
            read_text_checked(&root, "link-out/secret.txt", true).unwrap_err(),
            "Symlink points outside the project"
        );
        assert_eq!(
            image_data_url_checked(&root, "link-out/secret.png", true).unwrap_err(),
            "Symlink points outside the project"
        );
        assert!(write_text(
            &root,
            "link-out/secret.txt",
            "overwrite",
            &content_hash("top-secret"),
            true,
        )
        .is_err());

        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[test]
    fn windows_home_dir_resolves_userprofile_and_homedrive_and_refuses_home_root() {
        use std::ffi::OsString;

        let os = |value: &str| Some(OsString::from(value));
        assert_eq!(
            home_dir_from_env(true, None, os(r"C:\Users\Alice"), None, None),
            Some(PathBuf::from(r"C:\Users\Alice"))
        );
        assert_eq!(
            home_dir_from_env(
                true,
                os("/ignored"),
                os(r"C:\Users\Alice"),
                os("D:"),
                os(r"\Users\Bob")
            ),
            Some(PathBuf::from(r"C:\Users\Alice")),
            "USERPROFILE takes precedence on Windows"
        );
        assert_eq!(
            home_dir_from_env(true, None, None, os("C:"), os(r"\Users\Bob")),
            Some(PathBuf::from(r"C:\Users\Bob")),
            "HOMEDRIVE + HOMEPATH fallback on Windows"
        );
        assert_eq!(
            home_dir_from_env(true, os("/fallback/home"), os(""), os(""), os("")),
            Some(PathBuf::from("/fallback/home")),
            "HOME fallback when Windows profile vars are empty"
        );
        assert_eq!(
            home_dir_from_env(
                false,
                os("/Users/unix"),
                os(r"C:\Users\Win"),
                os("C:"),
                os(r"\Users\Bob")
            ),
            Some(PathBuf::from("/Users/unix")),
            "non-Windows uses HOME"
        );

        let win_home = home_dir_from_env(true, None, os(r"C:\Users\Alice"), None, None);
        assert_eq!(
            display_path_with_home(r"C:\Users\Alice\code\app", win_home.as_deref()),
            r"~\code\app"
        );
        assert_eq!(
            display_path_with_home(r"C:\Users\Alice", win_home.as_deref()),
            "~"
        );

        // Real filesystem check: a home folder resolved from USERPROFILE / HOMEDRIVE+HOMEPATH
        // is refused under View/Control scope (`full = false`) while a nested project is allowed.
        let base = std::env::temp_dir().join(format!(
            "pandacode-win-home-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let home = base.join("Users").join("Alice");
        let project = home.join("code").join("app");
        std::fs::create_dir_all(&project).unwrap();
        let resolved = home_dir_from_env(
            true,
            None,
            Some(home.as_os_str().to_os_string()),
            None,
            None,
        );
        assert_eq!(
            allow_root_with_home(&home, resolved.as_deref(), false).unwrap_err(),
            HOME_ROOT_REFUSED
        );
        assert_eq!(
            allow_root_with_home(&base, resolved.as_deref(), false).unwrap_err(),
            HOME_ROOT_REFUSED
        );
        assert!(allow_root_with_home(&home, resolved.as_deref(), true).is_ok());
        assert!(allow_root_with_home(&project, resolved.as_deref(), false).is_ok());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn connect_files_write_enforces_design_editable_hidden_text_locking_and_change_events() {
        let root = std::env::temp_dir().join(format!(
            "pandacode-connect-design-write-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let other_root = std::env::temp_dir().join(format!(
            "pandacode-connect-design-other-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(root.join(".pandacode/design")).unwrap();
        std::fs::create_dir_all(&other_root).unwrap();
        let root = root.canonicalize().unwrap();
        let other_root = other_root.canonicalize().unwrap();

        let design_v1 = "# Design System\n\nInitial spec.\n";
        let tokens_v1 = r##"{"color":{"bg":"#fff"}}"##;
        let home_v1 = "<main>Home v1</main>";
        let comments_v1 = "[]";
        let canvas_v1 = r#"{"boards":{}}"#;
        let note_v1 = "plain note\n";
        std::fs::write(root.join("DESIGN.md"), design_v1).unwrap();
        std::fs::write(root.join(".pandacode/design/tokens.json"), tokens_v1).unwrap();
        std::fs::write(root.join(".pandacode/design/home.html"), home_v1).unwrap();
        std::fs::write(root.join(".pandacode/design/comments.json"), comments_v1).unwrap();
        std::fs::write(root.join(".pandacode/design/canvas.json"), canvas_v1).unwrap();
        std::fs::write(root.join("notes.txt"), note_v1).unwrap();

        let store = StdMutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap());
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let other_project = store.lock().unwrap().add_project(&other_root).unwrap();
        let active_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        let archived_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        let completed_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        {
            let guard = store.lock().unwrap();
            guard
                .db
                .execute("UPDATE sessions SET archived=1 WHERE id=?1", [&archived_sid])
                .unwrap();
            guard
                .db
                .execute(
                    "UPDATE sessions SET task_stage='completed' WHERE id=?1",
                    [&completed_sid],
                )
                .unwrap();
        }

        // Archived and completed tasks are refused for DESIGN.md (case-insensitive) and .pandacode/design/*.
        for (sid, expected_err) in [(&archived_sid, "archived"), (&completed_sid, "completed")] {
            for (path, current) in [
                ("DESIGN.md", design_v1),
                ("design.md", design_v1),
                ("./DESIGN.md", design_v1),
                (".pandacode/design/tokens.json", tokens_v1),
                (".pandacode/design/home.html", home_v1),
                (".pandacode/design/comments.json", comments_v1),
                (".pandacode/design/canvas.json", canvas_v1),
                (".PANDACODE/DESIGN/tokens.json", tokens_v1),
            ] {
                let err = write_text_for_target(
                    &store,
                    &project.id,
                    Some(sid),
                    &root,
                    path,
                    "blocked",
                    &content_hash(current),
                    true,
                )
                .unwrap_err();
                assert!(
                    err.contains(expected_err),
                    "expected {expected_err} refusal for {path}, got: {err}"
                );
            }
        }
        assert_eq!(std::fs::read_to_string(root.join("DESIGN.md")).unwrap(), design_v1);
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/tokens.json")).unwrap(),
            tokens_v1
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/home.html")).unwrap(),
            home_v1
        );

        // Hidden / invisible control characters are rejected in DESIGN.md even on active tasks.
        for bad_text in [
            "# Design\u{200B} hidden zero-width\n",
            "# Design \u{202E}bidi override\n",
            "# Design \u{0007}bell control\n",
        ] {
            for doc_path in ["DESIGN.md", "design.md", "./DESIGN.md"] {
                let err = write_text_for_target(
                    &store,
                    &project.id,
                    Some(&active_sid),
                    &root,
                    doc_path,
                    bad_text,
                    &content_hash(design_v1),
                    true,
                )
                .unwrap_err();
                assert_eq!(err, DESIGN_DOC_HIDDEN, "{doc_path}: {bad_text:?}");
            }
        }
        assert_eq!(std::fs::read_to_string(root.join("DESIGN.md")).unwrap(), design_v1);

        // Checkout identity mismatch is rejected under the checkout write lock.
        let mismatch = write_text_for_target(
            &store,
            &other_project.id,
            None,
            &root,
            ".pandacode/design/tokens.json",
            r##"{"color":{"bg":"#000"}}"##,
            &content_hash(tokens_v1),
            true,
        )
        .unwrap_err();
        assert_eq!(mismatch, crate::checkout::CHECKOUT_CHANGED);

        // Active task writes to DESIGN.md and .pandacode/design/* succeed and report design-changed.
        let design_v2 = "# Design System\n\nUpdated with emoji 👩\u{200D}💻 and newlines.\n";
        let (reply, change) = write_text_for_target(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "DESIGN.md",
            design_v2,
            &content_hash(design_v1),
            true,
        )
        .unwrap();
        assert_eq!(reply["hash"], content_hash(design_v2));
        let change = change.expect("DESIGN.md must report a design change");
        assert_eq!(
            design_changed_payload(&project.id, Some(&active_sid), &change),
            json!({
                "projectId": project.id,
                "sessionId": active_sid,
                "kind": "system",
            })
        );

        let tokens_v2 = r##"{"color":{"bg":"#111"}}"##;
        let (_, change) = write_text_for_target(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            ".pandacode/design/tokens.json",
            tokens_v2,
            &content_hash(tokens_v1),
            true,
        )
        .unwrap();
        let change = change.expect("tokens.json must report a design change");
        assert_eq!(
            design_changed_payload(&project.id, Some(&active_sid), &change),
            json!({
                "projectId": project.id,
                "sessionId": active_sid,
                "kind": "system",
            })
        );

        let home_v2 = "<main>Home v2</main>";
        let (_, change) = write_text_for_target(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            ".pandacode/design/home.html",
            home_v2,
            &content_hash(home_v1),
            true,
        )
        .unwrap();
        let change = change.expect("home.html must report a design change");
        assert_eq!(
            design_changed_payload(&project.id, Some(&active_sid), &change),
            json!({
                "projectId": project.id,
                "sessionId": active_sid,
                "board": "home.html",
                "kind": "board",
            })
        );

        // Non-design file succeeds without emitting design-changed (even on archived thread).
        let (reply, non_design_change) = write_text_for_target(
            &store,
            &project.id,
            Some(&archived_sid),
            &root,
            "notes.txt",
            "updated note\n",
            &content_hash(note_v1),
            true,
        )
        .unwrap();
        assert_eq!(reply["hash"], content_hash("updated note\n"));
        assert_eq!(non_design_change, None);

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("DESIGN.md", root.join("alias.md")).unwrap();
            let err = write_text_for_target(
                &store,
                &project.id,
                Some(&active_sid),
                &root,
                "alias.md",
                "# via symlink\n",
                &content_hash(design_v2),
                true,
            )
            .unwrap_err();
            assert!(err.contains("symbolic link"), "symlink to DESIGN.md refused: {err}");
        }

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other_root);
    }

    #[cfg(unix)]
    #[test]
    fn unix_files_write_refuses_leaf_symlinks_and_enforces_local_design_mount() {
        let root = std::env::temp_dir().join(format!(
            "pandacode-connect-leaf-symlink-write-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(root.join(".pandacode/design")).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let root = root.canonicalize().unwrap();
        let root_str = root.to_string_lossy().into_owned();

        let other_v1 = "# Other markdown\n";
        let home_v1 = "<main>Home v1</main>";
        let tokens_v1 = r##"{"color":{"bg":"#fff"}}"##;
        let target_v1 = "regular target\n";
        std::fs::write(root.join("other.md"), other_v1).unwrap();
        std::fs::write(root.join(".pandacode/design/home.html"), home_v1).unwrap();
        std::fs::write(root.join(".pandacode/design/tokens.json"), tokens_v1).unwrap();
        std::fs::write(root.join("target.txt"), target_v1).unwrap();

        std::os::unix::fs::symlink("other.md", root.join("DESIGN.md")).unwrap();
        std::os::unix::fs::symlink(".pandacode/design/home.html", root.join("alias.html")).unwrap();
        std::os::unix::fs::symlink(".pandacode/design/tokens.json", root.join("alias.json"))
            .unwrap();
        std::os::unix::fs::symlink("target.txt", root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink("../target.txt", root.join("sub/nested-link.txt")).unwrap();

        let store = StdMutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap());
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let active_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;

        // 1. Symlinked DESIGN.md -> other.md is refused and leaves other.md untouched.
        for sid in [Some(active_sid.as_str()), None] {
            let err = write_text_for_target(
                &store,
                &project.id,
                sid,
                &root,
                "DESIGN.md",
                "# Overwritten\n",
                &content_hash(other_v1),
                true,
            )
            .unwrap_err();
            assert_eq!(err, SYMLINK_WRITE_REFUSED);
            assert!(!err.contains(&root_str), "error must not leak host path: {err}");
        }
        assert_eq!(
            write_text(&root, "DESIGN.md", "# Overwritten\n", &content_hash(other_v1), true)
                .unwrap_err(),
            SYMLINK_WRITE_REFUSED
        );
        assert_eq!(std::fs::read_to_string(root.join("other.md")).unwrap(), other_v1);
        assert!(
            std::fs::symlink_metadata(root.join("DESIGN.md"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // 2. Leaf symlinks into .pandacode/design/* are refused and leave targets untouched.
        for (link, target_path, current) in [
            ("alias.html", ".pandacode/design/home.html", home_v1),
            ("alias.json", ".pandacode/design/tokens.json", tokens_v1),
        ] {
            let err = write_text_for_target(
                &store,
                &project.id,
                Some(&active_sid),
                &root,
                link,
                "overwritten",
                &content_hash(current),
                true,
            )
            .unwrap_err();
            assert_eq!(err, SYMLINK_WRITE_REFUSED, "{link}");
            assert!(!err.contains(&root_str), "error must not leak host path: {err}");
            assert_eq!(
                write_text(&root, link, "overwritten", &content_hash(current), true).unwrap_err(),
                SYMLINK_WRITE_REFUSED,
                "direct write_text must refuse {link}"
            );
            assert_eq!(std::fs::read_to_string(root.join(target_path)).unwrap(), current);
        }

        // 3. Regular in-project leaf symlinks are refused for writes (while reads still work).
        assert_eq!(read_text_checked(&root, "link.txt", true).unwrap(), target_v1);
        for link in ["link.txt", "sub/nested-link.txt"] {
            let err = write_text_for_target(
                &store,
                &project.id,
                Some(&active_sid),
                &root,
                link,
                "overwritten\n",
                &content_hash(target_v1),
                true,
            )
            .unwrap_err();
            assert_eq!(err, SYMLINK_WRITE_REFUSED, "{link}");
            assert!(!err.contains(&root_str), "error must not leak host path: {err}");
            assert_eq!(
                write_text(&root, link, "overwritten\n", &content_hash(target_v1), true)
                    .unwrap_err(),
                SYMLINK_WRITE_REFUSED,
                "direct write_text must refuse {link}"
            );
        }
        assert_eq!(std::fs::read_to_string(root.join("target.txt")).unwrap(), target_v1);

        // 4. Design writes enforce local-only mount even when a caller enters under with_any_mount.
        std::fs::remove_file(root.join("DESIGN.md")).unwrap();
        let design_v1 = "# Real Design\n";
        std::fs::write(root.join("DESIGN.md"), design_v1).unwrap();
        crate::tool_images::with_simulated_remote_mounts(|| {
            crate::checkout::with_any_mount(|| {
                for (path, current) in [
                    ("DESIGN.md", design_v1),
                    (".pandacode/design/home.html", home_v1),
                ] {
                    assert!(
                        write_text_for_target(
                            &store,
                            &project.id,
                            Some(&active_sid),
                            &root,
                            path,
                            "remote overwrite",
                            &content_hash(current),
                            true,
                        )
                        .is_err(),
                        "remote mount design write must be refused for {path}"
                    );
                }
            });
        });
        assert_eq!(std::fs::read_to_string(root.join("DESIGN.md")).unwrap(), design_v1);
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/home.html")).unwrap(),
            home_v1
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
