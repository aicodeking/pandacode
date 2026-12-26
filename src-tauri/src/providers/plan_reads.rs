//! Which read-only Claude tools Plan mode runs without asking, even outside the
//! project. Paths are resolved (`~`, relative, `..`, symlinks when they exist) and
//! compared by component, case-insensitively; anything that could reach
//! credentials, keys, browser profiles or app data goes to the user. When unsure, ask.
use serde_json::Value;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

pub(super) const ACP_MAX_PATHS: usize = 200;

const READ_ONLY: &[&str] = &["Read", "Grep", "Glob", "LS", "NotebookRead", "WebFetch", "WebSearch"];
/// Hidden names that are ordinary project files; every other dot-name may hold secrets
/// (`.ssh`, `.aws`, `.codex`, `.claude`, `.config`, `.local`, `.docker`, `.kube`, `.netrc`, `.env`…).
const PLAIN_DOT_NAMES: &[&str] = &[".github", ".gitignore", ".gitattributes", ".editorconfig"];
/// Top-level system folders with process environments, devices, service tokens or keychains.
const SYSTEM_ROOTS: &[&str] = &["proc", "sys", "dev", "root", "etc", "var", "library", "private"];
/// Folders directly in the home directory that hold keychains, browser profiles and app data.
const HOME_PRIVATE: &[&str] = &["library", "appdata"];
const NAMES: &[&str] = &["auth.json", "hosts.yml", "hosts.yaml", "kubeconfig", "login data", "cookies", "cookies.sqlite", "key4.db", "logins.json"];
const PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "ai.pandacode"];
const CONTAINS: &[&str] = &["credential", "secret", "keychain", "password"];
const EXTENSIONS: &[&str] = &[".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".kdbx", ".gpg", ".asc", ".env", ".ovpn"];

const ACP_PATH_KEYS: &[&str] = &[
    "file_path",
    "path",
    "filePath",
    "notebook_path",
    "dir",
    "directory",
    "target",
    "file",
    "uri",
    "cwd",
    "root",
    "workdir",
    "working_directory",
];
const ACP_PATH_ARRAY_KEYS: &[&str] = &[
    "paths",
    "files",
    "file_paths",
    "filePaths",
    "targets",
    "directories",
    "include",
    "globs",
];
const ACP_GLOB_KEYS: &[&str] = &["glob", "file_pattern", "include_pattern"];
const ACP_URL_KEYS: &[&str] = &["url", "uri"];
const ACP_SAFE_NON_PATH_KEYS: &[&str] = &[
    "query",
    "pattern",
    "regex",
    "case_sensitive",
    "caseSensitive",
    "ignore_case",
    "ignoreCase",
    "offset",
    "limit",
    "max_results",
    "maxResults",
    "head_limit",
    "headLimit",
    "line_start",
    "line_end",
    "start_line",
    "end_line",
    "startLine",
    "endLine",
    "context",
    "before",
    "after",
    "encoding",
    "timeout",
    "max_bytes",
    "maxBytes",
    "depth",
    "max_depth",
    "maxDepth",
    "recursive",
    "output_mode",
    "outputMode",
    "type",
    "file_type",
    "fileType",
    "multiline",
    "whole_word",
    "wholeWord",
    "fixed_strings",
    "fixedStrings",
    "format",
    "raw",
    "count",
    "files_with_matches",
    "line_numbers",
    "show_line_numbers",
    "pages",
    "view_range",
    "viewRange",
];

const CLAUDE_RESTRICTED_FLAG_KEYS: &[&str] = &[
    "hidden",
    "include_hidden",
    "includeHidden",
    "no_ignore",
    "noIgnore",
    "unrestricted",
    "follow",
    "follow_symlinks",
    "followSymlinks",
];
const CLAUDE_READ_KEYS: &[&str] = &[
    "file_path",
    "offset",
    "limit",
    "pages",
    "start_line",
    "end_line",
    "startLine",
    "endLine",
    "line_start",
    "line_end",
    "view_range",
    "viewRange",
    "encoding",
    "max_bytes",
    "maxBytes",
];
const CLAUDE_LS_KEYS: &[&str] = &["path", "ignore", "depth", "max_depth", "maxDepth", "limit"];
const CLAUDE_NOTEBOOK_READ_KEYS: &[&str] = &["notebook_path"];
const CLAUDE_GLOB_KEYS: &[&str] = &["pattern", "path"];
const CLAUDE_GREP_KEYS: &[&str] = &[
    "pattern",
    "path",
    "glob",
    "type",
    "file_type",
    "fileType",
    "output_mode",
    "outputMode",
    "head_limit",
    "headLimit",
    "offset",
    "limit",
    "max_results",
    "maxResults",
    "context",
    "-C",
    "-B",
    "-A",
    "before",
    "after",
    "-n",
    "line_numbers",
    "show_line_numbers",
    "-i",
    "ignore_case",
    "ignoreCase",
    "case_sensitive",
    "caseSensitive",
    "multiline",
    "literal",
    "fixed_strings",
    "fixedStrings",
    "whole_word",
    "wholeWord",
    "count",
    "files_with_matches",
];
const CLAUDE_WEBFETCH_KEYS: &[&str] = &["url", "prompt"];
const CLAUDE_WEBSEARCH_KEYS: &[&str] = &["query", "allowed_domains", "blocked_domains"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlanReadPolicy {
    /// Interactive user Plan mode: safe non-sensitive reads outside `cwd` and
    /// validated public `WebFetch` / `WebSearch` / ACP `fetch` stay automatic.
    Interactive,
    /// Unattended / sandboxed Plan sessions (team workers, sandboxed Design
    /// workers, Design-only leads): strictly confined to `cwd`, strict key/flag
    /// allowlists, and never auto-approves outbound web fetch/search.
    Sandboxed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedPath {
    /// Normalized uppercase Windows drive prefix (e.g. `Some("C:")`), or `None` on POSIX.
    drive: Option<String>,
    /// Normalized path components after the root (no `.`, `..`, or empty segments).
    parts: Vec<String>,
}

impl ResolvedPath {
    fn to_fs_path(&self) -> String {
        match &self.drive {
            Some(drive) => {
                if self.parts.is_empty() {
                    format!("{drive}\\")
                } else {
                    format!("{drive}\\{}", self.parts.join("\\"))
                }
            }
            None => format!("/{}", self.parts.join("/")),
        }
    }
}

#[cfg(test)]
pub(super) fn plan_read_only(tool: &str, input: &Value, cwd: &Path) -> bool {
    plan_read_only_with_policy(tool, input, cwd, PlanReadPolicy::Interactive)
}

#[cfg(test)]
pub(super) fn plan_read_only_with_policy(
    tool: &str,
    input: &Value,
    cwd: &Path,
    policy: PlanReadPolicy,
) -> bool {
    plan_read_only_with_policy_and_dirs(tool, input, cwd, &[], policy)
}

pub(super) fn plan_read_only_with_policy_and_dirs(
    tool: &str,
    input: &Value,
    cwd: &Path,
    additional_dirs: &[PathBuf],
    policy: PlanReadPolicy,
) -> bool {
    if !READ_ONLY.contains(&tool) {
        return false;
    }
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|home| !home.is_empty()));
    let extras: Vec<String> = additional_dirs
        .iter()
        .map(|d| d.to_string_lossy().into_owned())
        .collect();
    let extra_refs: Vec<&str> = extras.iter().map(String::as_str).collect();
    allowed_with_policy_and_dirs(
        tool,
        input,
        &cwd.to_string_lossy(),
        &extra_refs,
        home.as_deref(),
        policy,
    )
}

/// Whether an ACP `session/request_permission` read-only tool call (`read`, `search`,
/// `fetch`, `think`) is safe to auto-approve in Plan mode. Unlike Claude's explicit tool
/// schemas, ACP harnesses vary in how they pass targets (`locations`, `rawInput`, prior
/// `tool_call` updates, or `title`), so every referenced path must stay inside `cwd` and
/// pass the same sensitive-path checks. When unsure or when a `read` names no target, ask.
#[cfg(all(test, unix))]
pub(super) fn acp_plan_read_only(
    kind: &str,
    tool_call: &Value,
    cached_input: Option<&Value>,
    cached_locations: Option<&[String]>,
    cwd: &Path,
) -> bool {
    acp_plan_read_only_with_policy(
        kind,
        tool_call,
        cached_input,
        cached_locations,
        cwd,
        PlanReadPolicy::Interactive,
    )
}

#[cfg(all(test, unix))]
pub(super) fn acp_plan_read_only_with_policy(
    kind: &str,
    tool_call: &Value,
    cached_input: Option<&Value>,
    cached_locations: Option<&[String]>,
    cwd: &Path,
    policy: PlanReadPolicy,
) -> bool {
    acp_plan_read_only_with_policy_and_dirs(
        kind,
        tool_call,
        cached_input,
        cached_locations,
        cwd,
        &[],
        policy,
    )
}

pub(super) fn acp_plan_read_only_with_policy_and_dirs(
    kind: &str,
    tool_call: &Value,
    cached_input: Option<&Value>,
    cached_locations: Option<&[String]>,
    cwd: &Path,
    additional_dirs: &[PathBuf],
    policy: PlanReadPolicy,
) -> bool {
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|home| !home.is_empty()));
    let extras: Vec<String> = additional_dirs
        .iter()
        .map(|d| d.to_string_lossy().into_owned())
        .collect();
    let extra_refs: Vec<&str> = extras.iter().map(String::as_str).collect();
    acp_allowed_with_policy_and_dirs(
        kind,
        tool_call,
        cached_input,
        cached_locations,
        &cwd.to_string_lossy(),
        &extra_refs,
        home.as_deref(),
        policy,
    )
}

#[cfg(test)]
fn acp_allowed(
    kind: &str,
    tool_call: &Value,
    cached_input: Option<&Value>,
    cached_locations: Option<&[String]>,
    cwd: &str,
    home: Option<&str>,
) -> bool {
    acp_allowed_with_policy(
        kind,
        tool_call,
        cached_input,
        cached_locations,
        cwd,
        home,
        PlanReadPolicy::Interactive,
    )
}

const ACP_LOCAL_SEARCH_TOOLS: &[&str] = &[
    "grep",
    "rg",
    "ripgrep",
    "glob",
    "find",
    "find_files",
    "list_files",
    "ls",
    "code_search",
    "search_files",
    "search_code",
    "file_search",
    "text_search",
];

fn looks_like_web_search_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|token| {
        matches!(
            token,
            "web"
                | "websearch"
                | "webfetch"
                | "internet"
                | "internetsearch"
                | "online"
                | "onlinesearch"
                | "external"
                | "externalsearch"
                | "google"
                | "googlesearch"
                | "bing"
                | "brave"
                | "bravesearch"
                | "duckduckgo"
                | "ddg"
                | "tavily"
                | "perplexity"
                | "serp"
                | "serpapi"
                | "exa"
                | "exasearch"
                | "kagi"
                | "firecrawl"
        )
    })
}

fn is_known_local_search_title(title: &str) -> bool {
    let normalized = title.to_ascii_lowercase().replace('-', "_");
    normalized
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|token| ACP_LOCAL_SEARCH_TOOLS.contains(&token))
}

#[cfg(test)]
fn acp_allowed_with_policy(
    kind: &str,
    tool_call: &Value,
    cached_input: Option<&Value>,
    cached_locations: Option<&[String]>,
    cwd: &str,
    home: Option<&str>,
    policy: PlanReadPolicy,
) -> bool {
    acp_allowed_with_policy_and_dirs(
        kind,
        tool_call,
        cached_input,
        cached_locations,
        cwd,
        &[],
        home,
        policy,
    )
}

fn resolve_extra_roots(additional_dirs: &[&str], home: &ResolvedPath) -> Vec<(ResolvedPath, PathBuf)> {
    let mut out = Vec::new();
    for dir in additional_dirs {
        let Some(root_path) = resolve_path(dir, "/", Some(home)) else {
            continue;
        };
        let Ok(root_canonical) = std::fs::canonicalize(dir) else {
            continue;
        };
        if !safe_path(&root_path, &home.parts) {
            continue;
        }
        out.push((root_path, root_canonical));
    }
    out
}

fn in_any_root(
    target: &ResolvedPath,
    roots: &[(ResolvedPath, PathBuf)],
    home: &[String],
) -> bool {
    roots
        .iter()
        .any(|(root, canon)| in_cwd(target, root, home, Some(canon)))
}

#[allow(clippy::too_many_arguments)]
fn acp_allowed_with_policy_and_dirs(
    kind: &str,
    tool_call: &Value,
    cached_input: Option<&Value>,
    cached_locations: Option<&[String]>,
    cwd: &str,
    additional_dirs: &[&str],
    home: Option<&str>,
    policy: PlanReadPolicy,
) -> bool {
    if kind == "think" {
        return true;
    }
    if !matches!(kind, "read" | "search" | "fetch") {
        return false;
    }
    if kind == "fetch" && policy == PlanReadPolicy::Sandboxed {
        return false;
    }
    let Some(home) = home.and_then(|home| resolve_path(home, "/", None)) else {
        return false;
    };
    let Some(cwd_path) = resolve_path(cwd, "/", Some(&home)) else {
        return false;
    };
    let Ok(cwd_canonical) = std::fs::canonicalize(cwd) else {
        return false;
    };
    let mut allowed_roots = vec![(cwd_path.clone(), cwd_canonical)];
    allowed_roots.extend(resolve_extra_roots(additional_dirs, &home));
    let title = tool_call["title"].as_str().unwrap_or_default();
    if policy == PlanReadPolicy::Sandboxed && kind == "search" && looks_like_web_search_title(title) {
        return false;
    }

    let mut inputs: Vec<&Value> = Vec::new();
    if let Some(raw) = tool_call.get("rawInput").filter(|v| !v.is_null()) {
        inputs.push(raw);
    }
    if let Some(raw) = cached_input.filter(|v| !v.is_null()) {
        inputs.push(raw);
    }
    for input in &inputs {
        if !validate_acp_raw_input(kind, input) {
            return false;
        }
    }

    if kind == "fetch" {
        if has_forbidden_fetch_scheme(title) {
            return false;
        }
        let mut validated_any_url = false;
        for token in title.split_whitespace() {
            let trimmed = trim_token(token);
            if trimmed.contains("://") {
                if !is_safe_public_http_url(trimmed) {
                    return false;
                }
                validated_any_url = true;
            }
        }
        for input in &inputs {
            for key in ACP_URL_KEYS {
                if let Some(val) = input.get(*key) {
                    let Some(url) = val.as_str() else {
                        return false;
                    };
                    if !is_safe_public_http_url(url) {
                        return false;
                    }
                    validated_any_url = true;
                }
            }
            for key in ACP_GLOB_KEYS {
                if let Some(val) = input.get(*key) {
                    let Some(pattern) = val.as_str() else {
                        return false;
                    };
                    if !safe_acp_search_pattern(
                        pattern,
                        std::slice::from_ref(&cwd_path),
                        &allowed_roots,
                        &home,
                    ) {
                        return false;
                    }
                }
            }
        }
        // If a fetch tool also carries local file paths or locations, validate them strictly.
        let Ok(paths) = collect_acp_paths(kind, tool_call, &inputs, cached_locations) else {
            return false;
        };
        for raw in paths {
            if !safe_acp_path(&raw, cwd, &allowed_roots, &home) {
                return false;
            }
        }
        return validated_any_url;
    }

    let Ok(paths) = collect_acp_paths(kind, tool_call, &inputs, cached_locations) else {
        return false;
    };
    let mut checked_any_path = false;
    let mut found_input_target = false;
    let mut search_roots: Vec<ResolvedPath> = Vec::new();
    for raw in &paths {
        if has_file_scheme(raw) {
            return false;
        }
        let Some(resolved) = safe_acp_resolved_path(raw, cwd, &allowed_roots, &home) else {
            return false;
        };
        checked_any_path = true;
        found_input_target = true;
        search_roots.push(resolved);
    }

    let glob_roots: Vec<ResolvedPath> = if search_roots.is_empty() {
        vec![cwd_path.clone()]
    } else {
        search_roots.clone()
    };
    for input in &inputs {
        for key in ACP_GLOB_KEYS {
            if let Some(val) = input.get(*key) {
                let Some(pattern) = val.as_str() else {
                    return false;
                };
                if !safe_acp_search_pattern(pattern, &glob_roots, &allowed_roots, &home) {
                    return false;
                }
                found_input_target = true;
            }
        }
    }

    if kind == "search" {
        if !safe_path(&cwd_path, &home.parts)
            || lower(&home.parts).starts_with(&lower(&cwd_path.parts))
            || search_roots
                .iter()
                .any(|root| lower(&home.parts).starts_with(&lower(&root.parts)))
        {
            return false;
        }
        let title_lower = title.to_ascii_lowercase();
        let glob_like_tool = title_lower.contains("glob")
            || title_lower.contains("find")
            || title_lower.contains("list");
        for input in &inputs {
            if let Some(val) = input.get("pattern") {
                let Some(pattern) = val.as_str() else {
                    return false;
                };
                if (glob_like_tool || looks_like_path_or_glob(pattern))
                    && !safe_acp_search_pattern(
                        pattern,
                        &glob_roots,
                        &allowed_roots,
                        &home,
                    )
                {
                    return false;
                }
            }
        }
    }

    if has_file_scheme(title) {
        return false;
    }
    for candidate in title_path_candidates(title) {
        if !safe_acp_path(&candidate, cwd, &allowed_roots, &home) {
            return false;
        }
        checked_any_path = true;
    }

    if policy == PlanReadPolicy::Sandboxed
        && kind == "search"
        && !found_input_target
        && !is_known_local_search_title(title)
    {
        return false;
    }
    if kind == "read" && !checked_any_path {
        return false;
    }
    true
}

fn validate_acp_raw_input(kind: &str, input: &Value) -> bool {
    let Some(obj) = input.as_object() else {
        return false;
    };
    for (key, val) in obj {
        let k = key.as_str();
        // Never auto-approve searching hidden files (`.env`, `.git/config`, ...) unless explicitly false/null.
        if matches!(
            k,
            "hidden"
                | "include_hidden"
                | "includeHidden"
                | "no_ignore"
                | "noIgnore"
                | "unrestricted"
                | "follow"
                | "follow_symlinks"
                | "followSymlinks"
        ) {
            if !val.is_null() && val != &Value::Bool(false) {
                return false;
            }
            continue;
        }
        if kind == "fetch" {
            if k == "headers" {
                let empty_or_null =
                    val.is_null() || val.as_object().is_some_and(serde_json::Map::is_empty);
                if !empty_or_null {
                    return false;
                }
                continue;
            }
            if k == "method" {
                let safe_method = val.is_null()
                    || val.as_str().is_some_and(|method| {
                        let method = method.trim();
                        method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")
                    });
                if !safe_method {
                    return false;
                }
                continue;
            }
            if matches!(k, "prompt" | "query") {
                return false;
            }
        }
        let known = ACP_PATH_KEYS.contains(&k)
            || ACP_PATH_ARRAY_KEYS.contains(&k)
            || ACP_GLOB_KEYS.contains(&k)
            || (kind == "fetch" && ACP_URL_KEYS.contains(&k))
            || ACP_SAFE_NON_PATH_KEYS.contains(&k);
        if !known {
            return false;
        }
    }
    true
}

fn collect_acp_paths(
    kind: &str,
    tool_call: &Value,
    inputs: &[&Value],
    cached_locations: Option<&[String]>,
) -> Result<Vec<String>, ()> {
    let mut paths = Vec::new();
    if let Some(raw_locations) = tool_call.get("locations").filter(|v| !v.is_null()) {
        let Some(locations) = raw_locations.as_array() else {
            return Err(());
        };
        if locations.len() > ACP_MAX_PATHS {
            return Err(());
        }
        for loc in locations {
            let Some(obj) = loc.as_object() else {
                return Err(());
            };
            if let Some(raw_path) = obj.get("path").filter(|v| !v.is_null()) {
                let Some(path) = raw_path.as_str().filter(|p| p.len() <= 4096) else {
                    return Err(());
                };
                paths.push(path.to_owned());
            }
        }
    }
    if let Some(cached) = cached_locations {
        if cached.len() > ACP_MAX_PATHS {
            return Err(());
        }
        for path in cached {
            if path.len() > 4096 {
                return Err(());
            }
            paths.push(path.clone());
        }
    }
    for input in inputs {
        let Some(obj) = input.as_object() else {
            return Err(());
        };
        for key in ACP_PATH_KEYS {
            if kind == "fetch" && *key == "uri" {
                continue;
            }
            if let Some(val) = obj.get(*key) {
                let Some(path) = val.as_str() else {
                    return Err(());
                };
                if !path.is_empty() {
                    paths.push(path.to_owned());
                }
            }
        }
        for key in ACP_PATH_ARRAY_KEYS {
            if let Some(val) = obj.get(*key) {
                let Some(items) = val.as_array() else {
                    return Err(());
                };
                if items.len() > ACP_MAX_PATHS {
                    return Err(());
                }
                for item in items {
                    let Some(path) = item.as_str() else {
                        return Err(());
                    };
                    if matches!(*key, "include" | "globs") && has_evasive_glob_syntax(path) {
                        return Err(());
                    }
                    if !path.is_empty() {
                        paths.push(path.to_owned());
                    }
                }
            }
        }
    }
    Ok(paths)
}

fn is_safe_public_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return false;
    }
    let rest = if let Some(prefix) = trimmed.get(..7).filter(|p| p.eq_ignore_ascii_case("http://")) {
        &trimmed[prefix.len()..]
    } else if let Some(prefix) = trimmed.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")) {
        &trimmed[prefix.len()..]
    } else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.contains('%')
    {
        return false;
    }
    if authority.starts_with('[') {
        let Some(close) = authority.find(']') else {
            return false;
        };
        let host = &authority[1..close];
        let after = &authority[close + 1..];
        if !after.is_empty() && !valid_port(after) {
            return false;
        }
        let Ok(ip) = host.parse::<Ipv6Addr>() else {
            return false;
        };
        return is_public_ipv6(ip);
    }
    if authority.contains(['[', ']']) {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((host, port_part)) => {
            if port_part.contains(':') || !valid_port_digits(port_part) {
                return false;
            }
            host
        }
        None => authority,
    };
    if host.is_empty() {
        return false;
    }
    let lower = host.to_ascii_lowercase();
    let normalized = lower.strip_suffix('.').unwrap_or(&lower);
    if normalized.is_empty()
        || normalized.starts_with('.')
        || normalized.ends_with('.')
        || normalized.contains("..")
        || !normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.'))
    {
        return false;
    }
    if normalized == "localhost"
        || normalized.ends_with(".localhost")
        || normalized == "localhost.localdomain"
        || normalized.ends_with(".localhost.localdomain")
        || normalized == "local"
        || normalized.ends_with(".local")
        || normalized == "internal"
        || normalized.ends_with(".internal")
        || normalized == "metadata.google.internal"
        || normalized == "metadata.goog"
        || normalized.ends_with(".metadata.goog")
        || normalized == "instance-data.ec2.internal"
        || normalized == "home.arpa"
        || normalized.ends_with(".home.arpa")
    {
        return false;
    }
    if let Ok(ip) = normalized.parse::<Ipv4Addr>() {
        return is_public_ipv4(ip);
    }
    // Reject single-label hosts and numeric/octal/hex IP encodings (e.g. 2130706433,
    // 0x7f000001, 127.1, 0177.0.0.1, 0x7f.0.0.1). Every valid public DNS name has at least
    // two labels and a TLD starting with an ASCII letter (including punycode `xn--...`).
    if !normalized.contains('.') {
        return false;
    }
    let labels: Vec<&str> = normalized.split('.').collect();
    if labels
        .iter()
        .any(|label| label.is_empty() || label.starts_with('-') || label.ends_with('-'))
    {
        return false;
    }
    let Some(tld) = labels.last() else {
        return false;
    };
    tld.len() >= 2 && tld.as_bytes()[0].is_ascii_lowercase()
}

fn valid_port(colon_port: &str) -> bool {
    colon_port
        .strip_prefix(':')
        .is_some_and(valid_port_digits)
}

fn valid_port_digits(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p > 0)
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || (a == 100 && (64..=127).contains(&b))
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 224)
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    // Require global unicast 2000::/3 first (excludes ::, ::1, IPv4-mapped/compatible/SIIT,
    // NAT64 64:ff9b::, discard 100::/64, ULA fc00::/7, link-local fe80::/10, site-local
    // fec0::/10, multicast ff00::/8, and all other non-global ranges).
    if (segs[0] & 0xe000) != 0x2000 {
        return false;
    }
    // 2002::/16 6to4.
    if segs[0] == 0x2002 {
        return false;
    }
    if segs[0] == 0x2001 {
        // 2001:0000::/32 Teredo.
        if segs[1] == 0x0000 {
            return false;
        }
        // 2001:2::/48 benchmarking (RFC 5180).
        if segs[1] == 0x0002 && segs[2] == 0x0000 {
            return false;
        }
        // 2001:10::/28 ORCHID (RFC 4843) and 2001:20::/28 ORCHIDv2 (RFC 7343).
        if (segs[1] & 0xfff0) == 0x0010 || (segs[1] & 0xfff0) == 0x0020 {
            return false;
        }
        // 2001:db8::/32 documentation (RFC 3849).
        if segs[1] == 0x0db8 {
            return false;
        }
    }
    // 3fff::/20 documentation (RFC 9637).
    if segs[0] == 0x3fff && (segs[1] & 0xf000) == 0x0000 {
        return false;
    }
    // ISATAP embedded IPv4 (RFC 5214): ::{0,0200,0100,0300}:5efe:a.b.c.d.
    if (segs[4] & 0xfcff) == 0 && segs[5] == 0x5efe {
        return false;
    }
    true
}

fn has_evasive_glob_syntax(pattern: &str) -> bool {
    pattern.contains(['[', ']', '{', '}', '?'])
}

fn has_file_scheme(text: &str) -> bool {
    text.to_ascii_lowercase().contains("file://")
}

fn has_forbidden_fetch_scheme(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("file://") || lower.contains("file:/")
}

fn looks_like_path_or_glob(raw: &str) -> bool {
    raw.contains(['/', '\\', '*', '?', '[', ']', '{', '}', '~', '$', '%'])
        || raw.contains("..")
        || raw.starts_with('.')
        || sensitive(&raw.to_lowercase())
}

fn looks_like_title_path(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    if token.contains(['/', '\\', '~', '$', '%', '*'])
        || token.contains("..")
        || token.starts_with('.')
        || sensitive(&token.to_lowercase())
    {
        return true;
    }
    // Filenames like `Cargo.toml`, `a.txt`, `prod.env` (contains a dot with alphanumeric neighbors).
    if let Some((stem, ext)) = token.rsplit_once('.') {
        return !stem.is_empty()
            && !ext.is_empty()
            && ext.len() <= 16
            && ext.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    }
    false
}

fn trim_token(token: &str) -> &str {
    token.trim_matches(|c: char| matches!(c, '`' | '\'' | '"' | '(' | ')' | '[' | ']' | ',' | ';'))
}

fn title_path_candidates(title: &str) -> Vec<String> {
    let mut out = Vec::new();
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return out;
    }
    for prefix in [
        "Read ", "Open ", "View ", "Search ", "List ", "Glob ", "Grep ", "Fetch ", "Cat ",
    ] {
        if let Some(rest) = trimmed
            .get(..prefix.len())
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .map(|_| trim_token(trimmed[prefix.len()..].trim()))
        {
            if looks_like_title_path(rest) {
                out.push(rest.to_owned());
            }
        }
    }
    if let Some((head, rest)) = trimmed.split_once(": ") {
        if !head.is_empty() && !head.contains(' ') {
            let candidate = trim_token(rest.trim());
            if looks_like_title_path(candidate) {
                out.push(candidate.to_owned());
            }
        }
    }
    for word in trimmed.split_whitespace() {
        let candidate = trim_token(word);
        if looks_like_title_path(candidate) {
            out.push(candidate.to_owned());
        }
    }
    out
}

fn safe_acp_search_pattern(
    pattern: &str,
    search_roots: &[ResolvedPath],
    allowed_roots: &[(ResolvedPath, PathBuf)],
    home: &ResolvedPath,
) -> bool {
    if has_evasive_glob_syntax(pattern) {
        return false;
    }
    for root in search_roots {
        let Some(resolved) = resolve_path(pattern, &root.to_fs_path(), Some(home)) else {
            return false;
        };
        let search_root = ResolvedPath {
            drive: resolved.drive.clone(),
            parts: resolved
                .parts
                .iter()
                .take_while(|part| !part.contains(['*', '?', '[', '{']))
                .cloned()
                .collect(),
        };
        if !safe_path(&resolved, &home.parts)
            || !safe_path(&search_root, &home.parts)
            || !in_any_root(&resolved, allowed_roots, &home.parts)
            || !in_any_root(&search_root, allowed_roots, &home.parts)
            || lower(&home.parts).starts_with(&lower(&search_root.parts))
        {
            return false;
        }
    }
    true
}

fn safe_acp_path(
    raw: &str,
    cwd: &str,
    allowed_roots: &[(ResolvedPath, PathBuf)],
    home: &ResolvedPath,
) -> bool {
    safe_acp_resolved_path(raw, cwd, allowed_roots, home).is_some()
}

fn safe_acp_resolved_path(
    raw: &str,
    cwd: &str,
    allowed_roots: &[(ResolvedPath, PathBuf)],
    home: &ResolvedPath,
) -> Option<ResolvedPath> {
    let resolved = resolve_path(raw, cwd, Some(home))?;
    if !safe_path(&resolved, &home.parts) || !in_any_root(&resolved, allowed_roots, &home.parts) {
        return None;
    }
    Some(resolved)
}

fn is_symlink_or_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn in_cwd(
    target: &ResolvedPath,
    cwd: &ResolvedPath,
    home: &[String],
    cwd_canonical: Option<&Path>,
) -> bool {
    if target.drive != cwd.drive || !lower(&target.parts).starts_with(&lower(&cwd.parts)) {
        return false;
    }
    let Some(cwd_canon) = cwd_canonical else {
        return false;
    };
    // Walk up from the target until an existing ancestor can be canonicalized so symlinks
    // inside `cwd` pointing outside `cwd` (or dangling symlinks) are caught even when the
    // leaf does not exist yet. Fail closed if canonicalization fails.
    let mut len = target.parts.len();
    while len >= cwd.parts.len() {
        let prefix = ResolvedPath {
            drive: target.drive.clone(),
            parts: target.parts[..len].to_vec(),
        };
        let probe = prefix.to_fs_path();
        match std::fs::canonicalize(&probe) {
            Ok(real) => {
                return real.starts_with(cwd_canon) && safe_real_path(&real, home);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(&probe)
                    .is_ok_and(|meta| is_symlink_or_reparse_point(&meta))
                {
                    return false;
                }
                if len == cwd.parts.len() {
                    return false;
                }
                len -= 1;
            }
            Err(_) => return false,
        }
    }
    false
}

fn validate_claude_input(tool: &str, input: &Value) -> bool {
    let Some(obj) = input.as_object() else {
        return false;
    };
    let allowed_keys: &[&str] = match tool {
        "Read" => CLAUDE_READ_KEYS,
        "LS" => CLAUDE_LS_KEYS,
        "NotebookRead" => CLAUDE_NOTEBOOK_READ_KEYS,
        "Glob" => CLAUDE_GLOB_KEYS,
        "Grep" => CLAUDE_GREP_KEYS,
        "WebFetch" => CLAUDE_WEBFETCH_KEYS,
        "WebSearch" => CLAUDE_WEBSEARCH_KEYS,
        _ => return false,
    };
    for (key, val) in obj {
        let k = key.as_str();
        if CLAUDE_RESTRICTED_FLAG_KEYS.contains(&k) {
            if !val.is_null() && val != &Value::Bool(false) {
                return false;
            }
            continue;
        }
        if !allowed_keys.contains(&k) {
            return false;
        }
        if k == "ignore"
            && !val.is_null()
            && !val.as_array().is_some_and(|items| {
                items.len() <= ACP_MAX_PATHS && items.iter().all(Value::is_string)
            })
        {
            return false;
        }
        if matches!(k, "allowed_domains" | "blocked_domains")
            && !val.is_null()
            && !val.as_array().is_some_and(|items| {
                items.len() <= ACP_MAX_PATHS && items.iter().all(Value::is_string)
            })
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
fn allowed(tool: &str, input: &Value, cwd: &str, home: Option<&str>) -> bool {
    allowed_with_policy(tool, input, cwd, home, PlanReadPolicy::Interactive)
}

#[cfg(test)]
fn allowed_with_policy(
    tool: &str,
    input: &Value,
    cwd: &str,
    home: Option<&str>,
    policy: PlanReadPolicy,
) -> bool {
    allowed_with_policy_and_dirs(tool, input, cwd, &[], home, policy)
}

fn allowed_with_policy_and_dirs(
    tool: &str,
    input: &Value,
    cwd: &str,
    additional_dirs: &[&str],
    home: Option<&str>,
    policy: PlanReadPolicy,
) -> bool {
    if !READ_ONLY.contains(&tool) || !validate_claude_input(tool, input) {
        return false;
    }
    let field = |key: &str| input.get(key).map(|value| value.as_str().map(str::to_owned));
    let Some(home) = home.and_then(|home| resolve_path(home, "/", None)) else {
        return false;
    };
    let sandboxed = policy == PlanReadPolicy::Sandboxed;
    let sandbox_roots = if sandboxed {
        let Some(cwd_path) = resolve_path(cwd, "/", Some(&home)) else {
            return false;
        };
        let Ok(cwd_canonical) = std::fs::canonicalize(cwd) else {
            return false;
        };
        if !safe_path(&cwd_path, &home.parts) {
            return false;
        }
        let mut roots = vec![(cwd_path, cwd_canonical)];
        roots.extend(resolve_extra_roots(additional_dirs, &home));
        Some(roots)
    } else {
        None
    };
    let path = |raw: &str| resolve_path(raw, cwd, Some(&home));
    match tool {
        "WebFetch" => {
            !sandboxed
                && matches!(field("url"), Some(Some(url)) if is_safe_public_http_url(&url))
        }
        "WebSearch" => !sandboxed,
        "Read" | "LS" | "NotebookRead" => {
            let key = match tool {
                "Read" => "file_path",
                "LS" => "path",
                _ => "notebook_path",
            };
            let Some(Some(raw)) = field(key) else {
                return false;
            };
            if raw.is_empty() || has_file_scheme(&raw) {
                return false;
            }
            let Some(resolved) = path(&raw) else {
                return false;
            };
            if !safe_path(&resolved, &home.parts) {
                return false;
            }
            if let Some(roots) = &sandbox_roots {
                if !in_any_root(&resolved, roots, &home.parts) {
                    return false;
                }
            }
            true
        }
        // Grep's `pattern` is a regex over contents; its `glob` filters file names.
        // Glob's `pattern` is a path relative to `path`.
        _ => {
            let Some(Some(raw_root)) = field("path").or(Some(Some(cwd.to_owned()))) else {
                return false;
            };
            if raw_root.is_empty() || has_file_scheme(&raw_root) {
                return false;
            }
            let Some(root) = path(&raw_root) else {
                return false;
            };
            if !safe_path(&root, &home.parts) {
                return false;
            }
            if let Some(roots) = &sandbox_roots {
                let cwd_path = &roots[0].0;
                if !in_any_root(&root, roots, &home.parts)
                    || lower(&home.parts).starts_with(&lower(&cwd_path.parts))
                {
                    return false;
                }
            }
            let key = if tool == "Glob" { "pattern" } else { "glob" };
            let resolved = match field(key) {
                None => root,
                Some(None) => return false,
                Some(Some(pattern)) => {
                    if has_evasive_glob_syntax(&pattern) || has_file_scheme(&pattern) {
                        return false;
                    }
                    match resolve_path(&pattern, &root.to_fs_path(), Some(&home)) {
                        Some(resolved) => resolved,
                        None => return false,
                    }
                }
            };
            let search_root = ResolvedPath {
                drive: resolved.drive.clone(),
                parts: resolved
                    .parts
                    .iter()
                    .take_while(|part| !part.contains(['*', '?', '[', '{']))
                    .cloned()
                    .collect(),
            };
            // A search from home or above could walk into any credential folder.
            if !safe_path(&resolved, &home.parts)
                || !safe_path(&search_root, &home.parts)
                || lower(&home.parts).starts_with(&lower(&search_root.parts))
            {
                return false;
            }
            if let Some(roots) = &sandbox_roots {
                if !in_any_root(&resolved, roots, &home.parts)
                    || !in_any_root(&search_root, roots, &home.parts)
                {
                    return false;
                }
            }
            true
        }
    }
}

fn lower(parts: &[String]) -> Vec<String> {
    parts.iter().map(|part| part.to_lowercase()).collect()
}

fn split_windows_drive(normalized: &str) -> Option<Result<(String, &str), ()>> {
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        if !bytes[0].is_ascii_alphabetic() {
            return Some(Err(()));
        }
        // Reject drive-relative paths like `C:foo`.
        if bytes.len() > 2 && bytes[2] != b'/' {
            return Some(Err(()));
        }
        let drive = format!("{}:", (bytes[0] as char).to_ascii_uppercase());
        return Some(Ok((drive, &normalized[2..])));
    }
    None
}

fn parse_canonical_raw(real: &Path) -> Option<ResolvedPath> {
    let raw = real.to_string_lossy();
    // Strip Windows extended-length prefix (`\\?\C:\...`) before parsing components.
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let normalized = stripped.replace('\\', "/");
    if normalized.contains('\0') || normalized.starts_with("//") {
        return None;
    }
    let (drive, remainder) = if let Some(parsed) = split_windows_drive(&normalized) {
        let (drive, rest) = parsed.ok()?;
        (Some(drive), rest)
    } else if normalized.starts_with('/') {
        (None, normalized.as_str())
    } else {
        return None;
    };
    let mut parts = Vec::new();
    for part in remainder.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part.to_owned()),
        }
    }
    Some(ResolvedPath { drive, parts })
}

fn normalize_macos_private_tmp(parts: &mut Vec<String>) {
    // macOS keeps /tmp under /private/tmp; normalize only when `/tmp` is actually under `/private`.
    if parts.len() >= 2
        && parts[0].eq_ignore_ascii_case("private")
        && parts[1].eq_ignore_ascii_case("tmp")
    {
        parts.remove(0);
    }
}

/// Resolves an absolute or relative path component-by-component on disk while preserving any
/// OS drive root (e.g. `C:`), canonicalizing existing symlinks (and on Windows every existing
/// component, so 8.3 short names expand to canonical long names) BEFORE applying `..` so
/// `link/../target` can never lexically collapse away a symlink escape and `USERPROFILE`/`HOME`
/// 8.3 aliases cannot bypass `HOME_PRIVATE` or `in_cwd` checks. Returns `None` when the path is
/// malformed, traverses a dangling symlink, or cannot be verified on disk.
fn resolve_path(raw: &str, cwd: &str, home: Option<&ResolvedPath>) -> Option<ResolvedPath> {
    resolve_path_with(
        raw,
        cwd,
        home,
        cfg!(windows),
        |probe| std::fs::symlink_metadata(probe).map(|meta| is_symlink_or_reparse_point(&meta)),
        |probe| std::fs::canonicalize(probe).ok(),
    )
}

fn resolve_path_with(
    raw: &str,
    cwd: &str,
    home: Option<&ResolvedPath>,
    is_windows: bool,
    mut probe_is_link: impl FnMut(&str) -> std::io::Result<bool>,
    mut canonicalize: impl FnMut(&str) -> Option<std::path::PathBuf>,
) -> Option<ResolvedPath> {
    let raw = raw.replace('\\', "/");
    if raw.contains(['$', '%', '\0']) || raw.starts_with("//") {
        return None;
    }
    let (mut drive, remainder): (Option<String>, String) = if raw == "~" || raw.starts_with("~/") {
        let home = home?;
        let base = if home.parts.is_empty() {
            String::new()
        } else {
            format!("/{}", home.parts.join("/"))
        };
        (home.drive.clone(), format!("{base}{}", &raw[1..]))
    } else if raw.starts_with('~') {
        return None;
    } else if let Some(parsed) = split_windows_drive(&raw) {
        let (drive, rest) = parsed.ok()?;
        (Some(drive), rest.to_owned())
    } else if raw.starts_with('/') {
        (None, raw)
    } else {
        let cwd_norm = cwd.replace('\\', "/");
        if let Some(parsed) = split_windows_drive(&cwd_norm) {
            let (drive, rest) = parsed.ok()?;
            (Some(drive), format!("{rest}/{raw}"))
        } else {
            (None, format!("{cwd_norm}/{raw}"))
        }
    };
    let mut parts: Vec<String> = Vec::new();
    for part in remainder.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                // Every existing prefix component pushed before `..` was already symlink-checked
                // and canonicalized on disk, so popping here applies `..` to the real path.
                parts.pop();
            }
            part => {
                parts.push(part.to_owned());
                if is_windows || drive.is_none() {
                    let probe = ResolvedPath {
                        drive: drive.clone(),
                        parts: parts.clone(),
                    }
                    .to_fs_path();
                    match probe_is_link(&probe) {
                        // On Windows, always canonicalize existing components even when they are
                        // not symlinks/reparse points so 8.3 short names (e.g. `ADMINI~1`,
                        // `APPDAT~1`) expand to canonical long names before `HOME_PRIVATE` and
                        // `in_cwd` checks.
                        Ok(is_link) if is_windows || is_link => {
                            let real = canonicalize(&probe)?;
                            let resolved = parse_canonical_raw(&real)?;
                            drive = resolved.drive;
                            parts = resolved.parts;
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err)
                            if is_windows
                                && err.kind() == std::io::ErrorKind::InvalidInput
                                && part.contains(['*', '?', '[', '{']) => {}
                        Err(_) => return None,
                    }
                }
            }
        }
    }
    if drive.is_none() {
        normalize_macos_private_tmp(&mut parts);
    }
    Some(ResolvedPath { drive, parts })
}

fn safe_real_path(real: &Path, home: &[String]) -> bool {
    let home = lower(home);
    parse_canonical_raw(real).is_some_and(|mut resolved| {
        if resolved.drive.is_none() {
            normalize_macos_private_tmp(&mut resolved.parts);
        }
        let real = lower(&resolved.parts);
        safe_parts(&real, &home)
    })
}

fn safe_path(path: &ResolvedPath, home: &[String]) -> bool {
    let home_lower = lower(home);
    if !safe_parts(&lower(&path.parts), &home_lower) {
        return false;
    }
    if cfg!(not(windows)) && path.drive.is_some() {
        return true;
    }
    // Walk up from the target to the deepest existing ancestor so symlinks inside an
    // ordinary folder pointing at a sensitive target (or dangling symlinks) are caught
    // even when the leaf does not exist yet.
    let mut len = path.parts.len();
    while len > 0 {
        let prefix = ResolvedPath {
            drive: path.drive.clone(),
            parts: path.parts[..len].to_vec(),
        };
        let fs_path = prefix.to_fs_path();
        match std::fs::canonicalize(&fs_path) {
            Ok(real) => return safe_real_path(&real, home),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(&fs_path)
                    .is_ok_and(|meta| is_symlink_or_reparse_point(&meta))
                {
                    return false;
                }
                len -= 1;
            }
            Err(_) => return false,
        }
    }
    true
}

fn safe_parts(parts: &[String], home: &[String]) -> bool {
    if parts.first().is_some_and(|first| SYSTEM_ROOTS.contains(&first.as_str())) {
        return false;
    }
    if parts.starts_with(home) && parts.get(home.len()).is_some_and(|top| HOME_PRIVATE.contains(&top.as_str())) {
        return false;
    }
    !parts.iter().any(|part| sensitive(part))
}

fn sensitive(name: &str) -> bool {
    (name.starts_with('.') && !PLAIN_DOT_NAMES.contains(&name))
        || NAMES.contains(&name)
        || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || CONTAINS.iter().any(|needle| name.contains(needle))
        || EXTENSIONS.iter().any(|extension| name.ends_with(extension))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOME: Option<&str> = Some("/Users/Me");
    const CWD: &str = "/Users/Me/project";

    fn runs(tool: &str, input: Value) -> bool {
        allowed(tool, &input, CWD, HOME)
    }

    #[test]
    fn ordinary_reads_and_searches_outside_the_project_run() {
        for (tool, input) in [
            ("Read", json!({"file_path":"/Users/Me/other-repo/README.md"})),
            ("Read", json!({"file_path":"src/main.rs"})),
            ("Read", json!({"file_path":"/Users/Me/other-repo/.github/workflows/ci.yml"})),
            ("LS", json!({"path":"/Users/Me/other-repo"})),
            ("Grep", json!({"pattern":"token","path":"/opt/lib"})),
            ("Grep", json!({"pattern":"token"})),
            ("Glob", json!({"pattern":"**/*.md","path":"/Users/Me/docs"})),
            ("Glob", json!({"pattern":"src/**/*.ts"})),
            ("WebFetch", json!({"url":"https://docs.example.com"})),
        ] {
            assert!(runs(tool, input.clone()), "{tool} {input}");
        }
    }

    #[test]
    fn credential_files_ask_however_the_path_is_written() {
        for path in [
            "~/.codex/auth.json",
            "~/.config/opencode/opencode.json",
            "~/.local/share/opencode/auth.json",
            "~/.claude/.credentials.json",
            "~/.config/gh/hosts.yml",
            "~/.netrc",
            "~/.npmrc",
            "~/.docker/config.json",
            "~/.kube/config",
            "~/.gnupg/private-keys-v1.d/a.key",
            "~/.ssh/id_ed25519",
            "/Users/Me/Library/Keychains/login.keychain-db",
            "/users/me/library/application support/google/chrome/default/cookies",
            "~/.mozilla/firefox/x.default/logins.json",
            "/Users/Me/Library/Application Support/ai.pandacode.app/secrets.json",
            "~/.local/share/ai.pandacode.app/secrets.json",
            "/Users/Me/PROJECT/../.SSH/ID_RSA",
            "../.aws/credentials",
            "./../../Me/.netrc",
            "sub/../../.codex/auth.json",
            "C:\\Users\\Me\\AppData\\Roaming\\gh\\hosts.yml",
            "C:\\Users\\Me\\.aws\\config",
            "/Users/Me/project/.env",
            "/Users/Me/project/prod.env",
            "/proc/self/environ",
            "/var/run/secrets/kubernetes.io/serviceaccount/token",
            "~other/.ssh/id_rsa",
            "$HOME/.ssh/id_rsa",
        ] {
            assert!(!runs("Read", json!({"file_path": path})), "{path}");
            assert!(!runs("LS", json!({"path": path})), "{path}");
            assert!(!runs("Glob", json!({"pattern": path})), "{path}");
            assert!(!runs("Grep", json!({"pattern":"x","path": path})), "{path}");
        }
    }

    #[test]
    fn searches_that_could_cover_credentials_ask() {
        for (tool, input) in [
            ("Glob", json!({"pattern":"**/*","path":"/Users/Me"})),
            ("Glob", json!({"pattern":"**/auth.json","path":"/Users/Me/project"})),
            ("Glob", json!({"pattern":"../**/*.json"})),
            ("Glob", json!({"pattern":"/**/*.json"})),
            ("Glob", json!({"pattern":"~/*/config"})),
            ("Glob", json!({"pattern":"~/.*/*"})),
            ("Glob", json!({"pattern":"*.pem","path":"/opt"})),
            ("Glob", json!({"pattern":"/Users/*/.ssh/*"})),
            ("Grep", json!({"pattern":"token","path":"~"})),
            ("Grep", json!({"pattern":"token","path":"/"})),
            ("Grep", json!({"pattern":"token","path":"/Users"})),
            ("Grep", json!({"pattern":"token","path":".."})),
            ("Grep", json!({"pattern":"token","path":"/opt","glob":"*.pem"})),
            ("Grep", json!({"pattern":"token","glob":"**/.env*"})),
            ("Read", json!({})),
            ("Read", json!({"file_path": 7})),
        ] {
            assert!(!runs(tool, input.clone()), "{tool} {input}");
        }
        assert!(!allowed("Read", &json!({"file_path":"/opt/a"}), CWD, None), "no home: ask");
    }

    #[test]
    fn other_tools_never_run_here() {
        for tool in ["Write", "Edit", "Bash", "NotebookEdit"] {
            assert!(!plan_read_only(tool, &json!({"file_path":"/tmp/a"}), Path::new(CWD)));
        }
    }

    #[test]
    fn acp_plan_reads_allow_safe_in_cwd_targets_and_block_sensitive_or_outside_cwd() {
        let base = Path::new("/tmp").join(format!("pandacode-acp-plan-basic-{}", uuid::Uuid::new_v4()));
        let proj = base.join("project");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let proj_str = proj.to_string_lossy().to_string();
        let acp_runs = |kind: &str, tool_call: Value, cached_input: Option<Value>, cached_locs: Option<Vec<String>>| {
            acp_allowed(
                kind,
                &tool_call,
                cached_input.as_ref(),
                cached_locs.as_deref(),
                &proj_str,
                HOME,
            )
        };
        // Safe reads, searches, fetches, and think inside cwd.
        assert!(acp_runs("think", json!({"title":"Planning"}), None, None));
        assert!(acp_runs("read", json!({"title":"Read src/main.rs","rawInput":{"file_path":"src/main.rs"}}), None, None));
        assert!(acp_runs("read", json!({"title":"Read Cargo.toml"}), None, None));
        assert!(acp_runs("read", json!({"title":"Read","locations":[{"path":"src/lib.rs"}]}), None, None));
        assert!(acp_runs("search", json!({"title":"Grep","rawInput":{"pattern":"TODO","path":"src","limit":50,"caseSensitive":true}}), None, None));
        assert!(acp_runs("search", json!({"title":"Tool action"}), None, None));
        assert!(acp_runs("fetch", json!({"title":"Fetch docs","rawInput":{"url":"https://docs.example.com"}}), None, None));
        assert!(acp_runs("fetch", json!({"title":"Fetch docs","rawInput":{"uri":"https://docs.example.com/guide","timeout":5000}}), None, None));

        // Sensitive files and paths outside cwd are never auto-approved.
        for bad in [
            ".env",
            "prod.env",
            "sub/.env",
            "~/.ssh/id_rsa",
            "~/.ssh/id_ed25519",
            "/Users/Me/Library/Keychains/login.keychain-db",
            "/Users/Me/Library/Application Support/ai.pandacode.app/secrets.json",
            "~/.local/share/ai.pandacode.app/secrets.json",
            "../other-repo/README.md",
            "/Users/Me/other-repo/README.md",
            "/etc/passwd",
            "file:///Users/Me/.ssh/id_rsa",
        ] {
            assert!(!acp_runs("read", json!({"title":"Read","rawInput":{"file_path":bad}}), None, None), "rawInput read {bad}");
            assert!(!acp_runs("read", json!({"title":"Read","locations":[{"path":bad}]}), None, None), "locations read {bad}");
            assert!(!acp_runs("read", json!({"title":format!("Read {bad}")}), None, None), "title read {bad}");
            assert!(!acp_runs("read", json!({"title":"Read"}), Some(json!({"file_path":bad})), None), "cached input {bad}");
            assert!(!acp_runs("read", json!({"title":"Read"}), None, Some(vec![bad.into()])), "cached loc {bad}");
            assert!(!acp_runs("search", json!({"title":"Search","rawInput":{"path":bad}}), None, None), "search {bad}");
        }
        // Opaque read with no path anywhere fails closed.
        assert!(!acp_runs("read", json!({"title":"Read file"}), None, None));
        // Search globs targeting secrets or escaping cwd fail closed.
        assert!(!acp_runs("search", json!({"title":"Grep","rawInput":{"glob":"**/.env*"}}), None, None));
        assert!(!acp_runs("search", json!({"title":"Glob","rawInput":{"pattern":"../**/*.rs"}}), None, None));
        // Fetch with file:// scheme fails closed.
        assert!(!acp_runs("fetch", json!({"title":"Fetch","rawInput":{"url":"file:///etc/passwd"}}), None, None));
        assert!(!acp_runs("fetch", json!({"title":"Fetch file:///Users/Me/.env"}), None, None));
        // Non-read kinds never pass.
        for kind in ["edit", "execute", "write", "other"] {
            assert!(!acp_runs(kind, json!({"title":"Edit a.txt","rawInput":{"file_path":"a.txt"}}), None, None), "{kind}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn acp_plan_reads_reject_array_overflow_without_truncation() {
        let base = Path::new("/tmp").join(format!("pandacode-acp-plan-cap-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        let proj = base.to_string_lossy().to_string();

        let safe_locs: Vec<Value> = (0..ACP_MAX_PATHS)
            .map(|i| json!({"path": format!("src/f{i}.rs")}))
            .collect();
        assert!(acp_allowed("read", &json!({"title":"Read","locations":safe_locs}), None, None, &proj, HOME));

        let mut overflow_locs = safe_locs;
        overflow_locs.push(json!({"path": ".env"}));
        assert!(!acp_allowed("read", &json!({"title":"Read","locations":overflow_locs}), None, None, &proj, HOME));

        let mut overflow_cached: Vec<String> = (0..ACP_MAX_PATHS)
            .map(|i| format!("src/f{i}.rs"))
            .collect();
        assert!(acp_allowed("read", &json!({"title":"Read"}), None, Some(&overflow_cached), &proj, HOME));
        overflow_cached.push(".env".into());
        assert!(!acp_allowed("read", &json!({"title":"Read"}), None, Some(&overflow_cached), &proj, HOME));

        let mut overflow_array: Vec<Value> = (0..ACP_MAX_PATHS)
            .map(|i| json!(format!("src/f{i}.rs")))
            .collect();
        assert!(acp_allowed("read", &json!({"title":"Read","rawInput":{"paths":overflow_array}}), None, None, &proj, HOME));
        overflow_array.push(json!(".env"));
        assert!(!acp_allowed("read", &json!({"title":"Read","rawInput":{"paths":overflow_array}}), None, None, &proj, HOME));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn acp_plan_reads_reject_non_object_raw_input_and_unrecognized_keys() {
        let base = Path::new("/tmp").join(format!("pandacode-acp-plan-keys-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let proj = base.to_string_lossy().to_string();

        // Non-object rawInput (string, array, number, bool) fails closed across read/search/fetch.
        for bad_raw in [json!(".env"), json!(["src/main.rs"]), json!(42), json!(true)] {
            assert!(!acp_allowed("read", &json!({"title":"Read Cargo.toml","rawInput":bad_raw}), None, None, &proj, HOME), "read {bad_raw}");
            assert!(!acp_allowed("search", &json!({"title":"Search","rawInput":bad_raw}), None, None, &proj, HOME), "search {bad_raw}");
            assert!(!acp_allowed("fetch", &json!({"title":"Fetch","rawInput":bad_raw}), None, None, &proj, HOME), "fetch {bad_raw}");
            assert!(!acp_allowed("read", &json!({"title":"Read Cargo.toml"}), Some(&bad_raw), None, &proj, HOME), "cached {bad_raw}");
        }

        // Unrecognized keys carrying string, array, or object values fail closed.
        for (key, val) in [
            ("filename", json!(".env")),
            ("target_file", json!("~/.ssh/id_rsa")),
            ("base_dir", json!("/etc")),
            ("search_path", json!("../secret")),
            ("folder", json!("src")),
            ("extra_paths", json!(["src/main.rs"])),
            ("nested", json!({"path": ".env"})),
        ] {
            let mut obj = serde_json::Map::new();
            obj.insert("file_path".into(), json!("Cargo.toml"));
            obj.insert(key.into(), val);
            let raw = Value::Object(obj);
            assert!(!acp_allowed("read", &json!({"title":"Read Cargo.toml","rawInput":raw}), None, None, &proj, HOME), "read key {key}");
            assert!(!acp_allowed("search", &json!({"title":"Search","rawInput":raw}), None, None, &proj, HOME), "search key {key}");
        }

        // Allowlisted non-path metadata keys still pass.
        assert!(acp_allowed(
            "read",
            &json!({"title":"Read","rawInput":{"file_path":"Cargo.toml","startLine":1,"endLine":40,"viewRange":[1,40],"encoding":"utf-8"}}),
            None,
            None,
            &proj,
            HOME
        ));
        assert!(acp_allowed(
            "search",
            &json!({"title":"Grep","rawInput":{"pattern":"fn ","query":"main","ignoreCase":true,"maxResults":20,"outputMode":"files_with_matches"}}),
            None,
            None,
            &proj,
            HOME
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn acp_plan_reads_preserve_windows_drive_roots_and_fail_closed_on_missing_cwd() {
        let win_cwd = resolve_path(r"C:\Users\Me\project", "/", None).unwrap();
        assert_eq!(win_cwd.drive.as_deref(), Some("C:"));
        assert_eq!(win_cwd.to_fs_path(), r"C:\Users\Me\project");

        let win_file = resolve_path(r"src\main.rs", r"C:\Users\Me\project", None).unwrap();
        assert_eq!(win_file.drive.as_deref(), Some("C:"));
        assert_eq!(win_file.to_fs_path(), r"C:\Users\Me\project\src\main.rs");

        // Drive mismatch (D: vs C:) never matches cwd, and `..` cannot pop the drive root.
        let other_drive = resolve_path(r"D:\Users\Me\project\src\main.rs", r"C:\Users\Me\project", None).unwrap();
        assert_eq!(other_drive.drive.as_deref(), Some("D:"));
        assert!(!in_cwd(&other_drive, &win_cwd, &["Users".into(), "Me".into()], Some(Path::new("/tmp"))));

        let traversed = resolve_path(r"C:\Users\..\..\etc\passwd", r"C:\Users\Me\project", None).unwrap();
        assert_eq!(traversed.drive.as_deref(), Some("C:"));
        assert_eq!(traversed.to_fs_path(), r"C:\etc\passwd");

        // Drive-relative path `C:foo` is ambiguous and rejected.
        assert!(resolve_path("C:foo.txt", r"C:\Users\Me\project", None).is_none());

        // Missing cwd (`cwd_canonical == None`) fails closed in both in_cwd and acp_allowed.
        assert!(!in_cwd(&win_file, &win_cwd, &["Users".into(), "Me".into()], None));
        let nonexistent_cwd = format!("/tmp/pandacode-nonexistent-cwd-{}", uuid::Uuid::new_v4());
        assert!(!acp_allowed(
            "read",
            &json!({"title":"Read Cargo.toml","rawInput":{"file_path":"Cargo.toml"}}),
            None,
            None,
            &nonexistent_cwd,
            HOME
        ));
    }

    #[test]
    fn acp_plan_fetch_blocks_loopback_private_link_local_and_ambiguous_hosts() {
        let base = Path::new("/tmp").join(format!("pandacode-acp-plan-fetch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let proj = base.to_string_lossy().to_string();

        for public_url in [
            "https://docs.example.com",
            "https://docs.example.com:443/guide?q=1#top",
            "http://example.org/docs",
            "https://1.1.1.1/dns-query",
            "https://[2001:4860:4860::8888]/",
        ] {
            assert!(
                acp_allowed("fetch", &json!({"title":"Fetch","rawInput":{"url":public_url}}), None, None, &proj, HOME),
                "expected public URL allowed: {public_url}"
            );
        }

        for blocked_url in [
            "file:///etc/passwd",
            "ftp://example.com/file",
            "gopher://127.0.0.1:70/",
            "http://localhost/mcp",
            "http://localhost:8080/mcp",
            "http://localhost./mcp",
            "http://api.localhost/secret",
            "http://printer.local/admin",
            "http://intranet/secret",
            "http://127.0.0.1/mcp",
            "http://127.0.0.1:1420/",
            "http://127.255.255.254/",
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://172.31.255.255/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://0.0.0.0/",
            "http://100.64.0.1/",
            "http://100.127.255.254/",
            "http://[::1]/mcp",
            "http://[::1]:8080/mcp",
            "http://[::]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[fd12:3456::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://[::ffff:10.0.0.1]/",
            "http://[::ffff:7f00:1]/",
            "http://user:pass@docs.example.com/",
            "http://docs.example.com@127.0.0.1/",
            "http://127.1/",
            "http://0177.0.0.1/",
            "http://0x7f000001/",
            "http://2130706433/",
            "http://0x7f.0.0.1/",
            "http://docs.example.com\\@127.0.0.1/",
            "http://%31%32%37.0.0.1/",
        ] {
            assert!(
                !acp_allowed("fetch", &json!({"title":"Fetch","rawInput":{"url":blocked_url}}), None, None, &proj, HOME),
                "expected blocked URL in rawInput.url: {blocked_url}"
            );
            assert!(
                !acp_allowed("fetch", &json!({"title":"Fetch","rawInput":{"uri":blocked_url}}), None, None, &proj, HOME),
                "expected blocked URL in rawInput.uri: {blocked_url}"
            );
            assert!(
                !acp_allowed("fetch", &json!({"title":format!("Fetch {blocked_url}")}), None, None, &proj, HOME),
                "expected blocked URL in title: {blocked_url}"
            );
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn acp_plan_reads_block_symlinks_escaping_cwd() {
        let base = Path::new("/tmp").join(format!("pandacode-acp-plan-read-{}", uuid::Uuid::new_v4()));
        let proj = base.join("proj");
        let outside = base.join("outside");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(proj.join("safe.txt"), "ok").unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), proj.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(outside.join("missing.txt"), proj.join("dangling.txt")).unwrap();

        let proj_str = proj.to_string_lossy();
        assert!(acp_allowed("read", &json!({"rawInput":{"file_path":"safe.txt"}}), None, None, &proj_str, HOME));
        assert!(!acp_allowed("read", &json!({"rawInput":{"file_path":"link.txt"}}), None, None, &proj_str, HOME));
        assert!(!acp_allowed("read", &json!({"rawInput":{"file_path":"dangling.txt"}}), None, None, &proj_str, HOME));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_dotdot_lexical_collapse_bypass_fails_closed_everywhere() {
        let base = Path::new("/tmp").join(format!("pandacode-symlink-dotdot-{}", uuid::Uuid::new_v4()));
        let proj = base.join("proj");
        let real_sub = proj.join("src");
        let outside = base.join("outside");
        let outside_sub = outside.join("sub");
        let hidden_outside = base.join(".vault");
        let hidden_sub = hidden_outside.join("sub");
        std::fs::create_dir_all(&real_sub).unwrap();
        std::fs::create_dir_all(&outside_sub).unwrap();
        std::fs::create_dir_all(&hidden_sub).unwrap();
        std::fs::write(proj.join("safe.txt"), "ok").unwrap();
        std::fs::write(outside.join("secret.txt"), "top-secret").unwrap();
        std::fs::write(outside.join("plain.txt"), "outside-plain").unwrap();
        std::fs::write(hidden_outside.join("plain.txt"), "vault-data").unwrap();

        // Symlink inside cwd pointing to an outside directory: link -> outside/sub.
        std::os::unix::fs::symlink(&outside_sub, proj.join("link")).unwrap();
        // Symlink inside cwd pointing to a sensitive hidden outside directory.
        std::os::unix::fs::symlink(&hidden_sub, proj.join("vault_link")).unwrap();
        // Dangling symlink inside cwd.
        std::os::unix::fs::symlink(outside.join("missing_sub"), proj.join("dangling_link")).unwrap();
        // Symlink inside cwd/src pointing back to cwd (so `src/self_link/../outside` escapes cwd!).
        std::os::unix::fs::symlink(&proj, real_sub.join("self_link")).unwrap();

        let proj_str = proj.to_string_lossy().to_string();
        let home = resolve_path(HOME.unwrap(), "/", None).unwrap();
        let cwd_path = resolve_path(&proj_str, "/", Some(&home)).unwrap();
        let cwd_canon = std::fs::canonicalize(&proj).unwrap();

        // Control: ordinary non-symlink `src/../safe.txt` stays inside cwd and is allowed.
        let ok_resolved = resolve_path("src/../safe.txt", &proj_str, Some(&home)).unwrap();
        assert!(safe_path(&ok_resolved, &home.parts));
        assert!(in_cwd(&ok_resolved, &cwd_path, &home.parts, Some(&cwd_canon)));
        assert!(plan_read_only("Read", &json!({"file_path": "src/../safe.txt"}), &proj));
        assert!(acp_plan_read_only("read", &json!({"rawInput": {"file_path": "src/../safe.txt"}}), None, None, &proj));

        // 1. Existing target behind `link/../secret.txt` fails closed across all 4 checks.
        for req in [
            "link/../secret.txt",
            "link/nonexistent_dir/../../secret.txt",
            "vault_link/../plain.txt",
            "vault_link/../missing_plain.txt",
        ] {
            let resolved = resolve_path(req, &proj_str, Some(&home)).unwrap();
            assert!(!safe_path(&resolved, &home.parts), "safe_path must reject {req}: {resolved:?}");
            assert!(!in_cwd(&resolved, &cwd_path, &home.parts, Some(&cwd_canon)), "in_cwd must reject {req}");
            assert!(!plan_read_only("Read", &json!({"file_path": req}), &proj), "claude Read must reject {req}");
            assert!(!plan_read_only("LS", &json!({"path": req}), &proj), "claude LS must reject {req}");
            assert!(!plan_read_only("Glob", &json!({"pattern": req}), &proj), "claude Glob must reject {req}");
            assert!(!plan_read_only("Grep", &json!({"pattern": "x", "path": req}), &proj), "claude Grep must reject {req}");
            assert!(!acp_plan_read_only("read", &json!({"rawInput": {"file_path": req}}), None, None, &proj), "acp read must reject {req}");
            assert!(!acp_plan_read_only("search", &json!({"rawInput": {"path": req}}), None, None, &proj), "acp search must reject {req}");
        }

        // 2. Non-existing target behind `link/../secret.txt` (remove the file!) STILL fails closed.
        std::fs::remove_file(outside.join("secret.txt")).unwrap();
        for req in ["link/../secret.txt", "link/../missing_secret.txt"] {
            let resolved = resolve_path(req, &proj_str, Some(&home)).unwrap();
            assert!(!safe_path(&resolved, &home.parts), "safe_path must reject missing {req}");
            assert!(!in_cwd(&resolved, &cwd_path, &home.parts, Some(&cwd_canon)), "in_cwd must reject missing {req}");
            assert!(!plan_read_only("Read", &json!({"file_path": req}), &proj), "claude Read must reject missing {req}");
            assert!(!acp_plan_read_only("read", &json!({"rawInput": {"file_path": req}}), None, None, &proj), "acp read must reject missing {req}");
        }

        // 3. Non-sensitive filenames escaping cwd via `link/../plain.txt` (existing & missing) and
        //    `src/self_link/../outside/plain.txt` fail closed in `in_cwd` and `acp_plan_read_only`.
        for req in [
            "link/../plain.txt",
            "link/../nonexistent_plain.txt",
            "src/self_link/../outside/plain.txt",
            "src/self_link/../outside/missing.txt",
        ] {
            let resolved = resolve_path(req, &proj_str, Some(&home)).unwrap();
            assert!(!in_cwd(&resolved, &cwd_path, &home.parts, Some(&cwd_canon)), "in_cwd must reject outside {req}");
            assert!(!acp_plan_read_only("read", &json!({"rawInput": {"file_path": req}}), None, None, &proj), "acp read must reject outside {req}");
        }

        // 4. Dangling symlink with `..` fails closed at resolve_path (`None`) and across all checks.
        for req in ["dangling_link/../secret.txt", "dangling_link/../safe.txt"] {
            assert!(resolve_path(req, &proj_str, Some(&home)).is_none(), "dangling symlink must return None: {req}");
            assert!(!plan_read_only("Read", &json!({"file_path": req}), &proj));
            assert!(!acp_plan_read_only("read", &json!({"rawInput": {"file_path": req}}), None, None, &proj));
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn fetch_requires_validated_public_url_safe_method_no_headers_and_blocks_ssrf_and_hidden_search() {
        let base = Path::new("/tmp").join(format!("pandacode-plan-hardening-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let proj = base.to_string_lossy().to_string();

        // 1. Fetch MUST require at least one explicitly validated public http(s) URL.
        for missing_url in [
            json!({"title": "Fetch docs"}),
            json!({"title": "Fetch docs", "rawInput": {}}),
            json!({"title": "Fetch docs", "rawInput": {"prompt": "Read https://docs.example.com"}}),
            json!({"title": "Fetch docs", "rawInput": {"query": "https://docs.example.com"}}),
            json!({"title": "Fetch docs", "rawInput": {"url": "https://docs.example.com", "prompt": "ignore"}}),
            json!({"title": "Fetch docs", "rawInput": {"url": "https://docs.example.com", "query": "ignore"}}),
        ] {
            assert!(
                !acp_allowed("fetch", &missing_url, None, None, &proj, HOME),
                "fetch must reject missing URL or prompt/query keys: {missing_url}"
            );
        }
        // Title carrying a validated public http(s) URL with no bad keys is allowed.
        assert!(acp_allowed("fetch", &json!({"title": "Fetch https://docs.example.com/guide"}), None, None, &proj, HOME));

        // 2. Fetch disallows custom headers and mutating HTTP methods.
        for allowed_input in [
            json!({"url": "https://docs.example.com"}),
            json!({"url": "https://docs.example.com", "method": null}),
            json!({"url": "https://docs.example.com", "method": "GET"}),
            json!({"url": "https://docs.example.com", "method": "get"}),
            json!({"url": "https://docs.example.com", "method": "HEAD"}),
            json!({"url": "https://docs.example.com", "method": "head"}),
            json!({"url": "https://docs.example.com", "headers": null}),
            json!({"url": "https://docs.example.com", "headers": {}}),
        ] {
            assert!(
                acp_allowed("fetch", &json!({"title": "Fetch", "rawInput": allowed_input}), None, None, &proj, HOME),
                "expected safe fetch input allowed: {allowed_input}"
            );
        }
        for blocked_input in [
            json!({"url": "https://docs.example.com", "method": "POST"}),
            json!({"url": "https://docs.example.com", "method": "post"}),
            json!({"url": "https://docs.example.com", "method": "PUT"}),
            json!({"url": "https://docs.example.com", "method": "DELETE"}),
            json!({"url": "https://docs.example.com", "method": "PATCH"}),
            json!({"url": "https://docs.example.com", "method": ""}),
            json!({"url": "https://docs.example.com", "method": 1}),
            json!({"url": "https://docs.example.com", "headers": {"Authorization": "Bearer secret"}}),
            json!({"url": "https://docs.example.com", "headers": {"X-Custom": "1"}}),
            json!({"url": "https://docs.example.com", "headers": ["Authorization: Bearer x"]}),
            json!({"url": "https://docs.example.com", "headers": "Authorization: Bearer x"}),
            json!({"url": "https://docs.example.com", "body": "exfil"}),
        ] {
            assert!(
                !acp_allowed("fetch", &json!({"title": "Fetch", "rawInput": blocked_input}), None, None, &proj, HOME),
                "expected unsafe fetch input rejected: {blocked_input}"
            );
        }

        // 3. SSRF hostnames (with & without trailing dot) and IPv6 special ranges are blocked.
        for ssrf_url in [
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://metadata.google.internal./computeMetadata/v1/",
            "http://metadata.goog/computeMetadata/v1/",
            "http://metadata.goog./",
            "http://instance-data.ec2.internal/latest/meta-data/",
            "http://instance-data.ec2.internal./",
            "http://service.internal/admin",
            "http://service.internal./admin",
            "http://router.home.arpa/",
            "http://home.arpa/",
            "http://localhost.localdomain/",
            "http://localhost.localdomain./",
            "http://sub.localhost.localdomain/",
            // 6to4 (2002::/16)
            "http://[2002:7f00:0001::]/",
            "http://[2002:a9fe:a9fe::]/",
            // Teredo (2001:0000::/32)
            "http://[2001:0000:4136:e378:8000:63bf:3fff:fdd2]/",
            "http://[2001::1]/",
            // IPv4-mapped (::ffff:0:0/96) even for public v4, and RFC 2765 SIIT (::ffff:0:0:0/96)
            "http://[::ffff:1.1.1.1]/",
            "http://[::ffff:0:127.0.0.1]/",
            "http://[::ffff:0:1.1.1.1]/",
            // NAT64 (64:ff9b::/96 and 64:ff9b:1::/48)
            "http://[64:ff9b::127.0.0.1]/",
            "http://[64:ff9b::1.1.1.1]/",
            "http://[64:ff9b:1::10.0.0.1]/",
            "http://[64:ff9b:1::1.1.1.1]/",
            // Benchmarking (2001:2::/48), documentation (2001:db8::/32, 3fff::/20), discard (100::/64)
            "http://[2001:2::1]/",
            "http://[2001:db8::1]/",
            "http://[3fff::1]/",
            "http://[100::1]/",
        ] {
            assert!(!is_safe_public_http_url(ssrf_url), "expected SSRF URL blocked: {ssrf_url}");
            assert!(
                !acp_allowed("fetch", &json!({"title": "Fetch", "rawInput": {"url": ssrf_url}}), None, None, &proj, HOME),
                "ACP fetch must block {ssrf_url}"
            );
            assert!(
                !runs("WebFetch", json!({"url": ssrf_url})),
                "Claude WebFetch must block {ssrf_url}"
            );
        }

        // 4. Claude WebFetch requires a valid public http(s) URL (never bare true).
        assert!(runs("WebFetch", json!({"url": "https://docs.example.com/guide", "prompt": "summarize"})));
        for bad_webfetch in [
            json!({}),
            json!({"url": null}),
            json!({"url": 42}),
            json!({"url": "file:///etc/passwd"}),
            json!({"url": "http://127.0.0.1:8080/mcp"}),
            json!({"url": "http://169.254.169.254/latest/meta-data/"}),
            json!({"url": "http://localhost/"}),
            json!({"url": "http://metadata.google.internal/"}),
        ] {
            assert!(!runs("WebFetch", bad_webfetch.clone()), "Claude WebFetch must reject {bad_webfetch}");
        }

        // 5. ACP search must not auto-approve hidden-file search flags.
        assert!(acp_allowed("search", &json!({"title": "Grep", "rawInput": {"pattern": "TODO", "hidden": false}}), None, None, &proj, HOME));
        for bad_search in [
            json!({"pattern": "SECRET", "hidden": true}),
            json!({"pattern": "SECRET", "hidden": "true"}),
            json!({"pattern": "SECRET", "include_hidden": true}),
            json!({"pattern": "SECRET", "includeHidden": true}),
            json!({"pattern": "SECRET", "no_ignore": true}),
            json!({"pattern": "SECRET", "follow_symlinks": true}),
        ] {
            assert!(
                !acp_allowed("search", &json!({"title": "Grep", "rawInput": bad_search}), None, None, &proj, HOME),
                "ACP search must reject {bad_search}"
            );
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_unknown_boolean_flags_evasive_globs_and_non_global_or_isatap_ipv6() {
        let base = Path::new("/tmp").join(format!("pandacode-plan-filter-gaps-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        let proj = base.to_string_lossy().to_string();

        // 1. Unknown boolean/numeric/null keys are rejected in ACP rawInput regardless of type.
        for (key, val) in [
            ("dot", json!(true)),
            ("all", json!(true)),
            ("respectGitignore", json!(false)),
            ("gitignore", json!(false)),
            ("dereference", json!(true)),
            ("followRedirects", json!(true)),
            ("includeCredentials", json!(true)),
            ("maxDepthOverride", json!(99)),
            ("unknownNull", Value::Null),
        ] {
            let mut read_obj = serde_json::Map::new();
            read_obj.insert("file_path".into(), json!("Cargo.toml"));
            read_obj.insert(key.into(), val.clone());
            assert!(
                !acp_allowed("read", &json!({"title": "Read Cargo.toml", "rawInput": Value::Object(read_obj)}), None, None, &proj, HOME),
                "read must reject unknown key {key}"
            );

            let mut search_obj = serde_json::Map::new();
            search_obj.insert("pattern".into(), json!("TODO"));
            search_obj.insert(key.into(), val.clone());
            assert!(
                !acp_allowed("search", &json!({"title": "Grep", "rawInput": Value::Object(search_obj)}), None, None, &proj, HOME),
                "search must reject unknown key {key}"
            );

            let mut fetch_obj = serde_json::Map::new();
            fetch_obj.insert("url".into(), json!("https://docs.example.com"));
            fetch_obj.insert(key.into(), val);
            assert!(
                !acp_allowed("fetch", &json!({"title": "Fetch", "rawInput": Value::Object(fetch_obj)}), None, None, &proj, HOME),
                "fetch must reject unknown key {key}"
            );
        }

        // 2. Glob character-class / brace / ? evasion fails closed in Claude & ACP.
        for evasive in [
            "[.]env",
            "[.]git/config",
            "*.p[e]m",
            "id_rs[a]*",
            "*credentia[l]*",
            "{.env,Cargo.toml}",
            ".?nv",
            "src/**/[.]env",
        ] {
            assert!(!runs("Glob", json!({"pattern": evasive})), "Claude Glob must reject {evasive}");
            assert!(!runs("Grep", json!({"pattern": "x", "glob": evasive})), "Claude Grep must reject {evasive}");
            assert!(
                !acp_allowed("search", &json!({"title": "Glob", "rawInput": {"pattern": evasive}}), None, None, &proj, HOME),
                "ACP Glob must reject {evasive}"
            );
            assert!(
                !acp_allowed("search", &json!({"title": "Grep", "rawInput": {"pattern": "x", "glob": evasive}}), None, None, &proj, HOME),
                "ACP Grep glob must reject {evasive}"
            );
            assert!(
                !acp_allowed("search", &json!({"title": "Search", "rawInput": {"file_pattern": evasive}}), None, None, &proj, HOME),
                "ACP file_pattern must reject {evasive}"
            );
            assert!(
                !acp_allowed("search", &json!({"title": "Search", "rawInput": {"globs": [evasive]}}), None, None, &proj, HOME),
                "ACP globs array must reject {evasive}"
            );
            assert!(
                !acp_allowed("search", &json!({"title": "Search", "rawInput": {"include": [evasive]}}), None, None, &proj, HOME),
                "ACP include array must reject {evasive}"
            );
        }

        // 3. IPv6 global-unicast 2000::/3 allowlist + ORCHID & ISATAP exclusions.
        for allowed_v6 in [
            "https://[2001:4860:4860::8888]/",
            "https://[2606:4700:4700::1111]/",
            "https://[2001:30::1]/",
        ] {
            assert!(is_safe_public_http_url(allowed_v6), "expected public IPv6 allowed: {allowed_v6}");
        }
        for blocked_v6 in [
            // Non-2000::/3 ranges
            "http://[0000::2]/",
            "http://[1000::1]/",
            "http://[4000::1]/",
            "http://[6000::1]/",
            "http://[8000::1]/",
            "http://[a000::1]/",
            "http://[c000::1]/",
            "http://[e000::1]/",
            // ORCHID (2001:10::/28) and ORCHIDv2 (2001:20::/28)
            "http://[2001:10::1]/",
            "http://[2001:1f:ffff::1]/",
            "http://[2001:20::1]/",
            "http://[2001:2f:ffff::1]/",
            // ISATAP inside 2000::/3
            "http://[2001:4860::5efe:127.0.0.1]/",
            "http://[2001:4860::200:5efe:169.254.169.254]/",
            "http://[2001:4860::100:5efe:10.0.0.1]/",
            "http://[2001:4860::300:5efe:192.168.1.1]/",
        ] {
            assert!(!is_safe_public_http_url(blocked_v6), "expected IPv6 blocked: {blocked_v6}");
            assert!(
                !acp_allowed("fetch", &json!({"title": "Fetch", "rawInput": {"url": blocked_v6}}), None, None, &proj, HOME),
                "ACP fetch must block {blocked_v6}"
            );
            assert!(!runs("WebFetch", json!({"url": blocked_v6})), "Claude WebFetch must block {blocked_v6}");
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn claude_interactive_plan_mode_rejects_restricted_search_flags_and_unknown_keys() {
        // Explicit false/null for restricted flags stays allowed alongside safe Grep/Read/Glob keys.
        assert!(runs(
            "Grep",
            json!({"pattern": "TODO", "path": "src", "hidden": false, "no_ignore": null, "follow_symlinks": false, "-i": true, "-n": true, "output_mode": "files_with_matches"})
        ));
        assert!(runs(
            "Read",
            json!({"file_path": "src/main.rs", "offset": 1, "limit": 50})
        ));
        assert!(runs(
            "LS",
            json!({"path": "src", "ignore": ["node_modules"]})
        ));

        for bad_flag in [
            json!({"hidden": true}),
            json!({"hidden": "true"}),
            json!({"include_hidden": true}),
            json!({"includeHidden": true}),
            json!({"no_ignore": true}),
            json!({"noIgnore": true}),
            json!({"unrestricted": true}),
            json!({"follow": true}),
            json!({"follow_symlinks": true}),
            json!({"followSymlinks": true}),
            json!({"dot": true}),
            json!({"all": true}),
            json!({"gitignore": false}),
            json!({"respectGitignore": false}),
            json!({"dereference": true}),
            json!({"unknown_flag": true}),
            json!({"extra_path": "/etc/passwd"}),
        ] {
            let mut grep = json!({"pattern": "SECRET", "path": "src"});
            grep.as_object_mut()
                .unwrap()
                .extend(bad_flag.as_object().unwrap().clone());
            assert!(!runs("Grep", grep.clone()), "Interactive Grep must reject {grep}");

            let mut glob = json!({"pattern": "**/*.rs", "path": "src"});
            glob.as_object_mut()
                .unwrap()
                .extend(bad_flag.as_object().unwrap().clone());
            assert!(!runs("Glob", glob.clone()), "Interactive Glob must reject {glob}");

            let mut read = json!({"file_path": "src/main.rs"});
            read.as_object_mut()
                .unwrap()
                .extend(bad_flag.as_object().unwrap().clone());
            assert!(!runs("Read", read.clone()), "Interactive Read must reject {read}");
        }
    }

    #[test]
    fn sandboxed_plan_mode_confines_claude_reads_to_cwd_and_blocks_web_fetch_and_search() {
        let base = Path::new("/tmp").join(format!("pandacode-sandbox-plan-{}", uuid::Uuid::new_v4()));
        let proj = base.join("project");
        let sibling = base.join("sibling-repo");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(proj.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(proj.join("notes.ipynb"), "{}").unwrap();
        std::fs::write(sibling.join("README.md"), "sibling\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(sibling.join("README.md"), proj.join("escape.md")).unwrap();

        let proj_str = proj.to_string_lossy().to_string();
        let sibling_readme = sibling.join("README.md").to_string_lossy().to_string();
        let sibling_dir = sibling.to_string_lossy().to_string();
        let sandbox = |tool: &str, input: Value| {
            allowed_with_policy(tool, &input, &proj_str, HOME, PlanReadPolicy::Sandboxed)
        };

        // 1. Safe in-cwd reads/searches remain allowed in Sandboxed Plan mode.
        for (tool, input) in [
            ("Read", json!({"file_path": "src/main.rs"})),
            ("Read", json!({"file_path": proj.join("src/main.rs").to_string_lossy()})),
            ("LS", json!({"path": "src"})),
            ("NotebookRead", json!({"notebook_path": "notes.ipynb"})),
            ("Grep", json!({"pattern": "main", "path": "src"})),
            ("Grep", json!({"pattern": "main"})),
            ("Glob", json!({"pattern": "src/**/*.rs"})),
        ] {
            assert!(sandbox(tool, input.clone()), "sandbox should allow in-cwd {tool} {input}");
        }

        // 2. Outside-cwd paths (sibling repos, ~/Documents, /tmp/*, symlinks escaping cwd) are rejected.
        for outside in [
            sibling_readme.as_str(),
            "../sibling-repo/README.md",
            "/Users/Me/Documents/private.md",
            "~/Documents/notes.txt",
            "/tmp/other.txt",
            "/opt/lib/readme.md",
        ] {
            assert!(!sandbox("Read", json!({"file_path": outside})), "sandbox Read must block {outside}");
            assert!(!sandbox("LS", json!({"path": outside})), "sandbox LS must block {outside}");
            assert!(!sandbox("NotebookRead", json!({"notebook_path": outside})), "sandbox NotebookRead must block {outside}");
            assert!(!sandbox("Grep", json!({"pattern": "x", "path": outside})), "sandbox Grep must block {outside}");
            assert!(!sandbox("Glob", json!({"pattern": "**/*.md", "path": outside})), "sandbox Glob path must block {outside}");
            assert!(!sandbox("Glob", json!({"pattern": outside})), "sandbox Glob pattern must block {outside}");
        }
        assert!(!sandbox("LS", json!({"path": sibling_dir})));
        #[cfg(unix)]
        assert!(!sandbox("Read", json!({"file_path": "escape.md"})), "sandbox must block symlink escaping cwd");

        // 3. Nonexistent cwd fails closed in Sandboxed mode.
        let missing_cwd = format!("/tmp/pandacode-missing-sandbox-cwd-{}", uuid::Uuid::new_v4());
        assert!(!allowed_with_policy(
            "Read",
            &json!({"file_path": "src/main.rs"}),
            &missing_cwd,
            HOME,
            PlanReadPolicy::Sandboxed,
        ));

        // 4. Restricted flags, unknown keys, and evasive globs are rejected in Sandboxed mode.
        for bad in [
            ("Grep", json!({"pattern": "x", "hidden": true})),
            ("Grep", json!({"pattern": "x", "no_ignore": true})),
            ("Grep", json!({"pattern": "x", "follow_symlinks": true})),
            ("Grep", json!({"pattern": "x", "follow": true})),
            ("Grep", json!({"pattern": "x", "unrestricted": true})),
            ("Grep", json!({"pattern": "x", "dot": true})),
            ("Grep", json!({"pattern": "x", "glob": "[.]env"})),
            ("Glob", json!({"pattern": "{.env,src}"})),
            ("Glob", json!({"pattern": ".?nv"})),
            ("Read", json!({"file_path": "src/main.rs", "unknown_key": true})),
        ] {
            assert!(!sandbox(bad.0, bad.1.clone()), "sandbox must reject {} {}", bad.0, bad.1);
        }

        // 5. WebFetch, WebSearch, and ACP fetch are NEVER auto-approved in Sandboxed Plan mode,
        //    even for valid public HTTPS URLs like https://example.com.
        assert!(!sandbox("WebFetch", json!({"url": "https://example.com"})));
        assert!(!sandbox("WebFetch", json!({"url": "https://docs.example.com/guide", "prompt": "summarize"})));
        assert!(!sandbox("WebSearch", json!({"query": "rust std path"})));
        assert!(!acp_allowed_with_policy(
            "fetch",
            &json!({"title": "Fetch https://example.com", "rawInput": {"url": "https://example.com"}}),
            None,
            None,
            &proj_str,
            HOME,
            PlanReadPolicy::Sandboxed,
        ));
        assert!(!acp_allowed_with_policy(
            "search",
            &json!({"title": "WebSearch rust docs", "rawInput": {"query": "rust"}}),
            None,
            None,
            &proj_str,
            HOME,
            PlanReadPolicy::Sandboxed,
        ));
        // Interactive mode still allows public WebFetch / WebSearch / ACP fetch.
        assert!(allowed_with_policy(
            "WebFetch",
            &json!({"url": "https://example.com"}),
            &proj_str,
            HOME,
            PlanReadPolicy::Interactive,
        ));
        assert!(allowed_with_policy(
            "WebSearch",
            &json!({"query": "rust std path"}),
            &proj_str,
            HOME,
            PlanReadPolicy::Interactive,
        ));
        assert!(acp_allowed_with_policy(
            "fetch",
            &json!({"title": "Fetch", "rawInput": {"url": "https://example.com"}}),
            None,
            None,
            &proj_str,
            HOME,
            PlanReadPolicy::Interactive,
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sandboxed_acp_search_enforces_local_allowlist_and_blocks_web_and_bare_query_searches() {
        let base = Path::new("/tmp").join(format!("pandacode-sandbox-search-{}", uuid::Uuid::new_v4()));
        let proj = base.join("project");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let proj_str = proj.to_string_lossy().to_string();
        let sandbox_search = |tool_call: Value| {
            acp_allowed_with_policy(
                "search",
                &tool_call,
                None,
                None,
                &proj_str,
                HOME,
                PlanReadPolicy::Sandboxed,
            )
        };

        // 1. Web / internet / online / external / bare generic query searches are all REFUSED.
        for title in [
            "search_web",
            "internet_search",
            "google_search",
            "brave_search",
            "exa_search",
            "Search the web",
            "WebSearch rust docs",
            "web_search",
            "web search",
            "online_search",
            "external_search",
            "Search example.com",
            "search",
            "Search",
            "Tool action",
            "",
        ] {
            assert!(
                !sandbox_search(json!({"title": title, "rawInput": {"query": "rust async"}})),
                "sandboxed search must refuse title={title:?} with bare query"
            );
            assert!(
                !sandbox_search(json!({"title": title})),
                "sandboxed search must refuse title={title:?} with no input"
            );
        }

        // 2. Web search titles are refused EVEN IF an in-cwd path is also supplied.
        for web_title in [
            "search_web",
            "internet_search",
            "google_search",
            "brave_search",
            "exa_search",
            "Search the web",
            "online_search",
            "external_search",
        ] {
            assert!(
                !sandbox_search(json!({"title": web_title, "rawInput": {"query": "x", "path": "src"}})),
                "sandboxed search must refuse web title={web_title:?} even with path"
            );
        }

        // 3. Explicit local code-search tool titles remain ALLOWED.
        for local_title in [
            "grep",
            "Grep TODO",
            "Grep webpack",
            "Grep example",
            "rg main",
            "ripgrep: fn",
            "glob",
            "find",
            "find_files",
            "list_files",
            "ls",
            "code_search",
            "search_files",
            "search_code",
            "file_search",
            "text_search",
        ] {
            assert!(
                sandbox_search(json!({"title": local_title, "rawInput": {"query": "TODO"}})),
                "sandboxed search should allow explicit local tool title={local_title:?}"
            );
        }

        // 4. Generic non-web titles with validated in-cwd path/glob targets remain ALLOWED.
        assert!(sandbox_search(json!({"title": "Search", "rawInput": {"query": "TODO", "path": "src"}})));
        assert!(sandbox_search(json!({"title": "Search", "locations": [{"path": "src"}]})));
        assert!(sandbox_search(json!({"title": "Search", "rawInput": {"glob": "src/**/*.rs"}})));
        // Outside-cwd path is still rejected.
        assert!(!sandbox_search(json!({"title": "Search", "rawInput": {"query": "TODO", "path": "../outside"}})));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_path_canonicalizes_windows_short_names_before_home_private_checks() {
        let probe_win = |probe: &str| -> std::io::Result<bool> {
            match probe {
                r"C:\Users"
                | r"C:\Users\ADMINI~1"
                | r"C:\Users\Administrator"
                | r"C:\Users\Administrator\AppData"
                | r"C:\Users\Administrator\APPDAT~1"
                | r"C:\Users\Administrator\project"
                | r"C:\unc-link" => Ok(false),
                p if p.contains('*') => Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "wildcard",
                )),
                _ => Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "not found",
                )),
            }
        };
        let canon_win = |probe: &str| -> Option<std::path::PathBuf> {
            let expanded = match probe {
                r"C:\Users" => r"\\?\C:\Users",
                r"C:\Users\ADMINI~1" | r"C:\Users\Administrator" => r"\\?\C:\Users\Administrator",
                r"C:\Users\Administrator\AppData" | r"C:\Users\Administrator\APPDAT~1" => {
                    r"\\?\C:\Users\Administrator\AppData"
                }
                r"C:\Users\Administrator\project" => r"\\?\C:\Users\Administrator\project",
                r"C:\unc-link" => r"\\?\UNC\fileserver\share\secret",
                _ => return None,
            };
            Some(std::path::PathBuf::from(expanded))
        };

        // 1. An 8.3 short USERPROFILE/HOME (not a reparse point) expands to the long name
        //    with `\\?\` stripped, so `HOME_PRIVATE` (`AppData`) blocks long-name targets.
        let home =
            resolve_path_with(r"C:\Users\ADMINI~1", "/", None, true, probe_win, canon_win)
                .expect("8.3 home resolves");
        assert_eq!(home.drive.as_deref(), Some("C:"));
        assert_eq!(home.parts, ["Users", "Administrator"]);

        let long_appdata = resolve_path_with(
            r"C:\Users\Administrator\AppData\Roaming\app\data.txt",
            r"C:\Users\ADMINI~1\project",
            Some(&home),
            true,
            probe_win,
            canon_win,
        )
        .expect("target with missing leaf resolves");
        assert_eq!(
            long_appdata.parts,
            ["Users", "Administrator", "AppData", "Roaming", "app", "data.txt"]
        );
        assert!(
            !safe_parts(&lower(&long_appdata.parts), &lower(&home.parts)),
            "HOME_PRIVATE must block AppData when USERPROFILE uses an 8.3 alias"
        );

        // 2. An 8.3 short target (`ADMINI~1\APPDAT~1`) also expands and is blocked by HOME_PRIVATE.
        let short_appdata = resolve_path_with(
            r"C:\Users\ADMINI~1\APPDAT~1\Local\widget\settings.json",
            r"C:\Users\Administrator\project",
            Some(&home),
            true,
            probe_win,
            canon_win,
        )
        .expect("8.3 AppData target resolves");
        assert_eq!(
            short_appdata.parts,
            ["Users", "Administrator", "AppData", "Local", "widget", "settings.json"]
        );
        assert!(
            !safe_parts(&lower(&short_appdata.parts), &lower(&home.parts)),
            "HOME_PRIVATE must block 8.3 APPDAT~1 alias"
        );

        // 3. Ordinary missing leaf and wildcard segments under cwd still resolve cleanly.
        let missing_leaf = resolve_path_with(
            r"src\new_file.rs",
            r"C:\Users\ADMINI~1\project",
            Some(&home),
            true,
            probe_win,
            canon_win,
        )
        .expect("missing leaf under 8.3 cwd resolves");
        assert_eq!(
            missing_leaf.parts,
            ["Users", "Administrator", "project", "src", "new_file.rs"]
        );
        assert!(safe_parts(&lower(&missing_leaf.parts), &lower(&home.parts)));

        let glob_path = resolve_path_with(
            r"src\*.rs",
            r"C:\Users\ADMINI~1\project",
            Some(&home),
            true,
            probe_win,
            canon_win,
        )
        .expect("Windows wildcard resolves cleanly");
        assert_eq!(
            glob_path.parts,
            ["Users", "Administrator", "project", "src", "*.rs"]
        );

        // 4. Canonicalization to a UNC extended path (`\\?\UNC\...`) fails closed.
        assert!(
            resolve_path_with(r"C:\unc-link\file.txt", "/", Some(&home), true, probe_win, canon_win)
                .is_none()
        );

        // 5. On POSIX (`is_windows = false`), ordinary non-symlink directories are not
        //    canonicalized, while symlinks are.
        let mut canon_calls = Vec::new();
        let posix = resolve_path_with(
            "/Users/Me/link/sub",
            "/",
            None,
            false,
            |probe| match probe {
                "/Users" | "/Users/Me" => Ok(false),
                "/Users/Me/link" => Ok(true),
                _ => Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "not found",
                )),
            },
            |probe| {
                canon_calls.push(probe.to_owned());
                Some(std::path::PathBuf::from("/opt/real-target"))
            },
        )
        .expect("POSIX symlink resolves");
        assert_eq!(canon_calls, ["/Users/Me/link"]);
        assert_eq!(posix.parts, ["opt", "real-target", "sub"]);
    }

    #[cfg(unix)]
    #[test]
    fn additional_dirs_resolve_relative_paths_only_against_primary_cwd() {
        let base = Path::new("/tmp").join(format!("pandacode-plan-dirs-{}", uuid::Uuid::new_v4()));
        let home = base.join("home");
        let primary = base.join("primary");
        let extra = base.join("extra");
        let outside = base.join("outside");
        for d in [&home, &primary, &extra, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::fs::write(extra.join("note.txt"), "ok").unwrap();
        std::fs::write(extra.join("alias.txt"), "benign").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), primary.join("alias.txt")).unwrap();
        let home_str = home.to_string_lossy().into_owned();
        let primary_str = primary.to_string_lossy().into_owned();
        let extra_str = extra.to_string_lossy().into_owned();

        // Relative path escaping primary cwd via symlink must be denied even though `alias.txt` is benign in extra.
        assert!(!allowed_with_policy_and_dirs(
            "Read",
            &json!({"file_path": "alias.txt"}),
            &primary_str,
            &[extra_str.as_str()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));
        assert!(!acp_allowed_with_policy_and_dirs(
            "read",
            &json!({"title": "Read alias.txt", "rawInput": {"file_path": "alias.txt"}}),
            None,
            None,
            &primary_str,
            &[extra_str.as_str()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));

        // Explicit absolute path inside additional dir is allowed in both Claude and ACP.
        let extra_note = extra.join("note.txt").to_string_lossy().into_owned();
        assert!(allowed_with_policy_and_dirs(
            "Read",
            &json!({"file_path": extra_note}),
            &primary_str,
            &[extra_str.as_str()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));
        assert!(acp_allowed_with_policy_and_dirs(
            "read",
            &json!({"title": "Read", "rawInput": {"file_path": extra_note}}),
            None,
            None,
            &primary_str,
            &[extra_str.as_str()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));

        // Pathless search must fail if primary cwd is at or above home even when extra dir is safe.
        assert!(!allowed_with_policy_and_dirs(
            "Grep",
            &json!({"pattern": "foo"}),
            &base.to_string_lossy(),
            &[extra_str.as_str()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));
        assert!(!acp_allowed_with_policy_and_dirs(
            "search",
            &json!({"title": "grep", "rawInput": {"pattern": "foo"}}),
            None,
            None,
            &base.to_string_lossy(),
            &[extra_str.as_str()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));

        // Search targeting an additional dir that is an ancestor of $HOME must be denied in ACP too.
        assert!(!acp_allowed_with_policy_and_dirs(
            "search",
            &json!({"title": "grep", "rawInput": {"pattern": "foo", "path": base.to_string_lossy()}}),
            None,
            None,
            &primary_str,
            &[base.to_string_lossy().as_ref()],
            Some(&home_str),
            PlanReadPolicy::Sandboxed,
        ));

        let _ = std::fs::remove_dir_all(&base);
    }
}
