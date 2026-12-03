//! PandaConnect methods for the `files` feature group: the computer's projects, a file browser
//! over a project's (or a task's) checkout, and `files.write` (Full) to save one text file. See `methods/mod.rs`
//! and docs/remote-access.md, "Adding a method".
//!
//! Every path goes through `path_param` (relative, no `..`, no `.git`) and then the desktop's
//! own `workspace` readers, which resolve symlinks and refuse anything outside the root. A
//! symlink inside the root that resolves into a `.git` folder is refused too ([`into_git`]).
//!
//! `files.read` text pages carry the whole file's `hash`; `files.write` saves only when its
//! `baseHash` still matches the file on disk, else it answers [`WRITE_CONFLICT`].
use super::{id_param, path_param, task_root, Access, Ctx, Method, Reply, Run, PAGE_BUDGET};
use crate::checkout_busy::reserve_idle_checkouts;
use crate::{AppState, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;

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
const WRITE_TASK_CHANGED: &str = "This task's checkout changed while saving. Try again.";
const WRITE_FILE_CHANGED: &str = "This file's checkout changed while saving. Try again.";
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
    match target {
        Target::Task(session_id) => {
            // Round 19: a bot task's workspace is refused by `sessionId` as by `projectId`.
            let task = super::super::host::workspace_task(state, session_id).await?;
            Ok((task.project_id, task_root(state, session_id).await?))
        }
        Target::Project(project_id) => {
            let store = state.store.clone();
            let project_id = project_id.clone();
            crate::blocking(move || {
                let store = store.lock().map_err(|e| e.to_string())?;
                if crate::bots::project_ids(&store)?.contains(&project_id) {
                    return Err("That project belongs to a bot.".into());
                }
                let root = store.workspace_root(&project_id, None)?;
                Ok((project_id, root))
            })
            .await
        }
    }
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
}

/// The user's home folder (`HOME`), when set.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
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

/// Refuses a secret file to a device below Full.
fn allow_secret(root: &Path, path: &str, full: bool) -> Result<()> {
    if !full && is_secret(root, path) {
        return Err(SECRET_REFUSED.into());
    }
    Ok(())
}

/// Round 12: refuses a regular file under `root` with more than one hard link, to every device,
/// for `files.read`, `files.image` and `files.write`. Follows symlinks (their target is what
/// would be read); a missing file is left to the readers' own errors.
/// The check itself is `workspace::hard_linked`, shared with the phone's diffs.
fn refuse_hard_link(root: &Path, path: &str) -> Result<()> {
    if crate::workspace::hard_linked(&root.join(path)) {
        return Err(HARD_LINK_REFUSED.into());
    }
    Ok(())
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

/// A project's path as the phone shows it: `~/…` below the home folder, else only the folder's
/// name (Round 20), so a checkout elsewhere (`/Volumes/<name>/…`) names no local path.
fn display_path(path: &str) -> String {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    match home.as_deref().and_then(|home| path.strip_prefix(home)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

// ---- projects.list ----

#[derive(Debug)]
struct Projects;

impl Run for Projects {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let store = ctx.state().store.clone();
            crate::blocking(move || {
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
                        json!({
                            "id": project.id,
                            "name": project.name,
                            "path": display_path(&project.path),
                            "repo": crate::github_hub::project_repo(root),
                            "chat": crate::chats::is_chat_folder(root),
                            "addedOrder": project.added_order,
                        })
                    })
                    .collect();
                Ok(json!({"projects": projects}))
            })
            .await
        })
    }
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
                if let Some(path) = &path {
                    outside_git(&root, path)?;
                }
                let entries = crate::workspace::list_files(&root, path.clone())?;
                let truncated = entries.len() >= 500;
                let entries: Vec<Value> = entries.into_iter().filter(|e| !into_git(&root, &e.path)).map(|e| json!({"name": e.name, "path": e.path, "dir": e.is_dir})).collect();
                Ok(json!({"path": path.unwrap_or_default(), "entries": entries, "truncated": truncated}))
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
                outside_git(&root, &path)?;
                allow_secret(&root, &path, full)?;
                refuse_hard_link(&root, &path)?;
                if is_image(&path) {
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
    outside_git(root, path)?;
    allow_secret(root, path, device_has_full)?;
    refuse_hard_link(root, path)?;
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

/// Opens `path` under `root` for a remote read. The canonical target must stay inside the
/// canonical root, out of `.git` and (below Full) off the secret list. The final component is
/// opened without following symlinks. The handle must be a regular file with one link and the
/// same identity as the target checked beforehand. Returns the canonical target and the open file.
fn open_checked(root: &Path, path: &str, full: bool, not_regular: &str) -> Result<(PathBuf, std::fs::File)> {
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    let target = root.join(path).canonicalize().map_err(|e| e.to_string())?;
    let inside = target.strip_prefix(&base).map_err(|_| "Symlink points outside the project")?;
    if names_git(inside) {
        return Err("That file is not available.".into());
    }
    if !full && (is_secret_path(Path::new(path)) || is_secret_path(&target)) {
        return Err(SECRET_REFUSED.into());
    }
    let file = open_checked_target(&target, not_regular)?;
    Ok((target, file))
}

#[cfg(unix)]
fn open_checked_target(target: &Path, not_regular: &str) -> Result<std::fs::File> {
    // Before opening: opening a FIFO blocks until a writer appears, and a device never ends.
    let checked = std::fs::symlink_metadata(target).map_err(|e| e.to_string())?;
    if !checked.is_file() {
        return Err(not_regular.into());
    }
    if link_count(&checked) > 1 {
        return Err(HARD_LINK_REFUSED.into());
    }
    let file = open_no_follow(target).map_err(|_| FILE_CHANGED.to_owned())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() {
        return Err(not_regular.into());
    }
    if link_count(&opened) > 1 {
        return Err(HARD_LINK_REFUSED.into());
    }
    if !same_file(&opened, &checked) {
        return Err(FILE_CHANGED.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn open_checked_target(target: &Path, not_regular: &str) -> Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let checked = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(target)
        .map_err(|e| e.to_string())?;
    let checked_info = windows_regular_file_info(&checked).map_err(|_| not_regular.to_owned())?;
    if checked_info.links > 1 {
        return Err(HARD_LINK_REFUSED.into());
    }

    let file = open_no_follow(target).map_err(|_| FILE_CHANGED.to_owned())?;
    let opened_info = windows_regular_file_info(&file).map_err(|_| FILE_CHANGED.to_owned())?;
    if opened_info.links > 1 {
        return Err(HARD_LINK_REFUSED.into());
    }
    if (
        opened_info.volume_serial,
        opened_info.index_high,
        opened_info.index_low,
    ) != (
        checked_info.volume_serial,
        checked_info.index_high,
        checked_info.index_low,
    ) {
        return Err(FILE_CHANGED.into());
    }
    Ok(file)
}

/// Opens without following a symlink at the last component or blocking on a Unix FIFO.
fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };

        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
            .open(path)?;
        windows_regular_file_info(&file)?;
        Ok(file)
    }
}

#[cfg(windows)]
fn windows_regular_file_info(
    file: &std::fs::File,
) -> std::io::Result<crate::workspace::WindowsFileInfo> {
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    };

    let info = crate::workspace::windows_file_info(file)
        .ok_or_else(|| std::io::Error::other("Could not inspect the opened file"))?;
    if info.attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).0 != 0 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(info)
}

#[cfg(unix)]
fn link_count(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}
#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}
/// Reads up to `limit` bytes from the handle; None when the file is (or grew) larger.
fn read_bounded(file: &std::fs::File, limit: u64) -> Result<Option<Vec<u8>>> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

/// `files.read`'s text, from the checked handle, with `workspace::read_file`'s rules.
fn read_text_checked(root: &Path, path: &str, full: bool) -> Result<String> {
    let (_, file) = open_checked(root, path, full, TEXT_NOT_REGULAR)?;
    read_text_handle(&file)
}

fn read_text_handle(file: &std::fs::File) -> Result<String> {
    if file.metadata().map_err(|e| e.to_string())?.len() > TEXT_LIMIT {
        return Err(TEXT_TOO_LARGE.into());
    }
    let bytes = read_bounded(file, TEXT_LIMIT)?.ok_or(TEXT_TOO_LARGE)?;
    if bytes.contains(&0) {
        return Err("Binary files cannot be previewed as text".into());
    }
    String::from_utf8(bytes).map_err(|_| "File is not UTF-8 text".into())
}

/// A workspace image as a `data:` URL, from the checked handle, with `workspace::image_data_url`'s
/// type and size rules (the type comes from the resolved file's extension).
fn image_data_url_checked(root: &Path, path: &str, full: bool) -> Result<String> {
    use base64::Engine;
    let target = root.join(path).canonicalize().map_err(|e| e.to_string())?;
    let mime = image_mime(&target)?;
    let (opened, file) = open_checked(root, path, full, IMAGE_UNAVAILABLE)?;
    if opened != target {
        return Err(FILE_CHANGED.into());
    }
    if file.metadata().map_err(|e| e.to_string())?.len() > IMAGE_LIMIT {
        return Err(IMAGE_UNAVAILABLE.into());
    }
    let bytes = read_bounded(&file, IMAGE_LIMIT)?.ok_or(IMAGE_UNAVAILABLE)?;
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn image_mime(target: &Path) -> Result<&'static str> {
    Ok(match target.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => return Err("Only PNG, JPEG, GIF, WebP and SVG images can be shown".into()),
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
                let entries = crate::workspace::search_files(&root, query, Some(MAX_SEARCH))?;
                let shown = |path: &str| !into_git(&root, path) && (full || !is_secret(&root, path));
                let entries: Vec<Value> = entries.into_iter().filter(|e| shown(&e.path)).take(MAX_SEARCH).map(|e| json!({"name": e.name, "path": e.path, "dir": e.is_dir})).collect();
                Ok(json!({"entries": entries}))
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

impl Run for Grep {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (_, root) = resolve(&ctx.state(), &self.target).await?;
            let full = device_has_full(&ctx);
            let Grep { query, match_case, whole_word, regex, .. } = *self;
            crate::blocking(move || {
                allow_root(&root, full)?;
                // Hard-linked files are never read for a phone, as `files.read` refuses them.
                let result = crate::workspace::search_text_for_phone(&root, &query, match_case, whole_word, regex)?;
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

impl Run for Write {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            // Saving can plant hooks (`.claude/settings.json`, `.husky/*`) that run later as the
            // user, so it needs the host's Full access like a shell does.
            super::terminal::require_full_access_to(ctx.full_access, super::terminal::EDIT_FILES)?;
            let reply = self.save(&ctx.state(), device_has_full(&ctx)).await?;
            use tauri::Emitter as _;
            let _ = ctx.app.emit("sessions-changed", ());
            Ok(reply)
        })
    }
}

impl Write {
    async fn save(self, state: &AppState, full: bool) -> Result<Value> {
        let (root, file_checkout, reservation) =
            reserve_current_target_checkout(state, &self.target, &self.path, |checkouts| {
                reserve_idle_checkouts(state, checkouts, WRITE_RUNNING)
            })
            .await?;
        let Self { path, text, base_hash, .. } = self;
        crate::blocking(move || {
            let _reservation = reservation;
            write_text(&root, &path, &text, &base_hash, full, &file_checkout)
        })
        .await
    }
}

#[path = "files_checkout.rs"]
mod checkout;
use checkout::*;

#[cfg(test)]
pub(super) async fn running_in_state(state: &AppState, root: &Path) -> Result<bool> {
    running_in_state_excluding(state, root, None).await
}

/// `running_in_state` that ignores `exclude_session`'s own run and pending exit: the one shared
/// matcher in `checkout_busy` (agents snapshotted before pending exits, canonicalizing off the
/// runtime, and respecting active checkout reservations).
#[cfg(test)]
pub(super) async fn running_in_state_excluding(state: &AppState, root: &Path, exclude_session: Option<&str>) -> Result<bool> {
    let root = root.to_path_buf();
    crate::checkout_busy::any_checkout_busy_or_reserved_excluding(state, std::slice::from_ref(&root), exclude_session).await
}

/// Saves `text` over an existing text file under `root` when it still hashes to `base_hash`.
/// Writes go one at a time, through a temporary sibling renamed over the file (keeping its mode).
fn write_text(
    root: &Path,
    path: &str,
    text: &str,
    base_hash: &str,
    full: bool,
    reserved_checkout: &Path,
) -> Result<Value> {
    static WRITES: StdMutex<()> = StdMutex::new(());
    let _one = WRITES.lock().map_err(|e| e.to_string())?;
    let checked_file = || -> Result<PathBuf> {
        let file = canonical_write_file(root, path).map_err(|_| WRITE_FILE_CHANGED)?;
        if file_checkout_identity(&file)? != reserved_checkout {
            return Err(WRITE_FILE_CHANGED.into());
        }
        Ok(file)
    };
    let file = checked_file()?;
    if !full && (is_secret_path(Path::new(path)) || is_secret_path(&file)) {
        return Err(SECRET_REFUSED.into());
    }
    let handle = open_checked_target(&file, TEXT_NOT_REGULAR)?;
    let current = read_text_handle(&handle).map_err(|error| match unreadable(path, &error) {
        Some(_) if error.starts_with("File exceeds") => "This file is too large to edit on the phone.".to_owned(),
        Some(_) => "Only text files can be edited on the phone.".to_owned(),
        None => error,
    })?;
    if content_hash(&current) != base_hash {
        // A retry of a save that already landed (the reply was lost): the file already holds
        // exactly this text, so answer as the first save did instead of a conflict.
        if current == text {
            return Ok(json!({"path": path, "hash": content_hash(text), "total": text.len()}));
        }
        return Err(WRITE_CONFLICT.into());
    }
    let permissions = handle.metadata().map_err(|e| e.to_string())?.permissions();
    drop(handle);
    let name = file.file_name().and_then(|n| n.to_str()).ok_or("That file is not available.")?;
    let temp = file.with_file_name(format!(".{name}.pandacode-{}.tmp", uuid::Uuid::new_v4().simple()));
    if checked_file()? != file {
        return Err(WRITE_FILE_CHANGED.into());
    }
    let save_error = |error| format!("Couldn't save {path}: {error}");
    let saved = (|| {
        std::fs::write(&temp, text)
            .and_then(|()| std::fs::set_permissions(&temp, permissions))
            .map_err(save_error)?;
        // Recheck the requested path after staging the replacement, before publishing it.
        if checked_file()? != file {
            return Err(WRITE_FILE_CHANGED.into());
        }
        std::fs::rename(&temp, &file).map_err(save_error)
    })();
    if saved.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    saved?;
    Ok(json!({"path": path, "hash": content_hash(text), "total": text.len()}))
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
    resolved.strip_prefix(&root).is_ok_and(names_git)
}

fn names_git(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str().to_str().is_some_and(|name| name.eq_ignore_ascii_case(".git")))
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
#[path = "files_tests.rs"]
mod tests;
