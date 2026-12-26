//! Multi-folder workspace normalization, alias assignment, mention expansion, and prompt context.
//!
//! All path normalization helpers take an explicit `windows: bool` flag so Windows drive-letter
//! (`C:\repo-a`, `D:\repo-b`), UNC (`\\server\share`), and verbatim (`\\?\`) paths can be
//! unit-tested deterministically on every host OS.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Most additional folders attached to one project (excluding the primary root).
pub const MAX_ADDITIONAL_FOLDERS: usize = 32;
/// Longest custom alias accepted for a workspace folder.
pub const MAX_WORKSPACE_ALIAS: usize = 48;

/// An extra root folder persisted on a project alongside its primary `path`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFolder {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// Validation result returned when adding or inspecting a workspace folder path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFolderValidation {
    pub path: String,
    pub alias: String,
    pub is_dir: bool,
    pub is_git_repo: bool,
    pub duplicate: bool,
}

/// Per-folder worktree override stored in `session_worktrees`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWorktree {
    pub folder_path: String,
    pub worktree_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
}

/// One resolved root folder for a project (and optional task session).
///
/// When a session has an active worktree for this folder, `path` points at the worktree checkout
/// while `base_path` retains the registered project folder path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedRoot {
    /// Stable normalized identifier matching the base folder path.
    pub key: String,
    /// Unique alias used for UI labels, `@<alias>/...` mentions, and `<workspace_roots>`.
    pub alias: String,
    /// Effective path to operate on (active worktree path if isolated, otherwise `base_path`).
    pub path: PathBuf,
    /// Registered project folder path (primary or additional).
    pub base_path: PathBuf,
    pub is_primary: bool,
    pub is_worktree: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
}

/// True when `raw` starts with a Windows drive prefix such as `C:\`, `D:/`, or `\\?\C:\`.
pub fn is_windows_drive_path(raw: &str) -> bool {
    let trimmed = raw.strip_prefix(r"\\?\").or_else(|| raw.strip_prefix(r"\??\")).unwrap_or(raw);
    let bytes = trimmed.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// True when `raw` starts with a Windows UNC prefix (`\\server\share` or `\\?\UNC\server\share`).
pub fn is_windows_unc_path(raw: &str) -> bool {
    if raw.starts_with(r"\\?\UNC\") {
        return true;
    }
    raw.starts_with(r"\\") && !raw.starts_with(r"\\?\")
}

/// Strips Windows verbatim prefixes (`\\?\C:\...`, `\\?\UNC\server\share\...`, `\??\C:\...`)
/// when `windows` is true; leaves POSIX paths untouched.
fn strip_verbatim_on(raw: &str, windows: bool) -> String {
    if !windows {
        return raw.to_owned();
    }
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\").or_else(|| raw.strip_prefix(r"\??\UNC\")) {
        let parts: Vec<&str> = unc.split(['\\', '/']).filter(|part| !part.is_empty()).collect();
        if parts.len() >= 2 {
            return format!(r"\\{}", parts.join(r"\"));
        }
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\").or_else(|| raw.strip_prefix(r"\??\")) {
        if rest.len() >= 2
            && rest.as_bytes()[0].is_ascii_alphabetic()
            && rest.as_bytes()[1] == b':'
        {
            return rest.to_owned();
        }
    }
    raw.to_owned()
}

/// Normalizes a workspace root path string without joining it onto any other root.
///
/// - On Windows (or when `windows` is true): strips verbatim prefixes, converts `/` to `\`,
///   collapses redundant internal separators (preserving leading `\\` for UNC paths),
///   uppercases drive letters (`c:\repo` → `C:\repo`), and trims trailing `\` except drive
///   roots (`C:\`) and bare UNC share roots (`\\server\share`).
/// - On POSIX: converts `\` only when empty/invalid? No — POSIX filenames may technically
///   contain backslashes, so only redundant `/` are collapsed and trailing `/` is trimmed
///   except for root `/`.
pub fn normalize_workspace_path_on(raw: &str, windows: bool) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Folder path cannot be empty.".into());
    }
    if trimmed.contains('\0') {
        return Err("Folder path cannot contain NUL bytes.".into());
    }
    if windows {
        let plain = strip_verbatim_on(trimmed, true).replace('/', r"\");
        let is_unc = plain.starts_with(r"\\");
        if is_unc {
            let parts: Vec<&str> = plain
                .trim_start_matches('\\')
                .split('\\')
                .filter(|p| !p.is_empty())
                .collect();
            if parts.len() < 2 {
                return Err("Invalid UNC folder path.".into());
            }
            return Ok(format!(r"\\{}", parts.join(r"\")));
        }
        let bytes = plain.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = (bytes[0] as char).to_ascii_uppercase();
            let rest = &plain[2..];
            if rest.is_empty() {
                return Ok(format!(r"{drive}:\"));
            }
            let parts: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty()).collect();
            if parts.is_empty() {
                return Ok(format!(r"{drive}:\"));
            }
            return Ok(format!(r"{drive}:\{}", parts.join(r"\")));
        }
        let parts: Vec<&str> = plain.split('\\').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            return Err("Invalid folder path.".into());
        }
        let prefix = if plain.starts_with('\\') { r"\" } else { "" };
        return Ok(format!("{prefix}{}", parts.join(r"\")));
    }
    // POSIX normalization: collapse duplicate `/` and drop trailing `/` except root `/`.
    let absolute = trimmed.starts_with('/');
    let parts: Vec<&str> = trimmed.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return if absolute {
            Ok("/".into())
        } else {
            Err("Invalid folder path.".into())
        };
    }
    if absolute {
        Ok(format!("/{}", parts.join("/")))
    } else {
        Ok(parts.join("/"))
    }
}

/// Normalizes a workspace root path using the host OS rules, except that explicit Windows
/// drive/UNC paths are normalized with Windows rules on every platform (so stored cross-platform
/// paths stay intact).
pub fn normalize_workspace_path(raw: &str) -> Result<String, String> {
    let windows = cfg!(windows) || is_windows_drive_path(raw) || is_windows_unc_path(raw);
    normalize_workspace_path_on(raw, windows)
}

/// Stable comparison key for deduplicating workspace roots.
pub fn workspace_path_key_on(raw: &str, windows: bool) -> String {
    match normalize_workspace_path_on(raw, windows) {
        Ok(norm) if windows => norm.to_lowercase(),
        Ok(norm) => norm,
        Err(_) => {
            if windows {
                raw.trim().replace('/', r"\").to_lowercase()
            } else {
                raw.trim().to_owned()
            }
        }
    }
}

/// Stable comparison key using host OS rules (plus Windows detection for drive/UNC literals).
pub fn workspace_path_key(raw: &str) -> String {
    let windows = cfg!(windows) || is_windows_drive_path(raw) || is_windows_unc_path(raw);
    workspace_path_key_on(raw, windows)
}

/// Derives a safe default alias from the last segment of either a POSIX or Windows path.
pub fn default_folder_alias(path: &str) -> String {
    let trimmed = path.trim();
    let windows = cfg!(windows) || is_windows_drive_path(trimmed) || is_windows_unc_path(trimmed);
    let normalized = normalize_workspace_path_on(trimmed, windows).unwrap_or_else(|_| trimmed.to_owned());
    let candidate = if windows {
        let bare = normalized.trim_end_matches('\\');
        if bare.len() == 2 && bare.as_bytes()[0].is_ascii_alphabetic() && bare.as_bytes()[1] == b':' {
            bare[..1].to_ascii_lowercase()
        } else {
            bare.rsplit('\\').next().unwrap_or(bare).to_owned()
        }
    } else {
        let bare = normalized.trim_end_matches('/');
        if bare.is_empty() {
            "root".to_owned()
        } else {
            bare.rsplit('/').next().unwrap_or(bare).to_owned()
        }
    };
    let sanitized: String = candidate
        .chars()
        .map(|ch| {
            if ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '/' | '\\' | '@' | '"' | '\'' | '\u{201C}' | '\u{201D}' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';')
            {
                '-'
            } else {
                ch
            }
        })
        .collect();
    let compact = sanitized.trim_matches(['-', '.']);
    let truncated: String = compact.chars().take(MAX_WORKSPACE_ALIAS).collect();
    if truncated.is_empty() {
        "folder".to_owned()
    } else {
        truncated
    }
}

/// Validates and trims an explicit workspace folder alias.
pub fn normalize_alias(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(char::is_control) {
        return Err("A folder alias cannot contain control characters.".into());
    }
    if trimmed.chars().any(|ch| {
        ch.is_whitespace()
            || matches!(ch, '/' | '\\' | '@' | '"' | '\'' | '\u{201C}' | '\u{201D}' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';')
    }) {
        return Err("A folder alias cannot contain spaces, slashes, quotes, or @.".into());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("A folder alias cannot be '.' or '..'.".into());
    }
    if trimmed.chars().count() > MAX_WORKSPACE_ALIAS {
        return Err(format!("A folder alias can be at most {MAX_WORKSPACE_ALIAS} characters."));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Picks a unique alias (case-insensitive) by suffixing `-2`, `-3`, ... on collision.
pub fn assign_unique_alias(desired: &str, taken_lower: &mut HashSet<String>) -> String {
    let base = if desired.trim().is_empty() { "folder" } else { desired.trim() };
    let lower = base.to_lowercase();
    if taken_lower.insert(lower) {
        return base.to_owned();
    }
    let mut index = 2usize;
    loop {
        let suffix = format!("-{index}");
        let max_base = MAX_WORKSPACE_ALIAS.saturating_sub(suffix.len());
        let stem: String = base.chars().take(max_base).collect();
        let candidate = format!("{stem}{suffix}");
        if taken_lower.insert(candidate.to_lowercase()) {
            return candidate;
        }
        index += 1;
    }
}

/// Normalizes, validates, and deduplicates `additional_folders` against `primary_path` and each other.
pub fn normalize_additional_folders_on(
    primary_path: &str,
    folders: Vec<WorkspaceFolder>,
    windows: bool,
) -> Result<Vec<WorkspaceFolder>, String> {
    let primary_key = workspace_path_key_on(primary_path, windows);
    let mut seen_paths = HashSet::new();
    seen_paths.insert(primary_key);

    let mut seen_aliases = HashSet::new();
    seen_aliases.insert(default_folder_alias(primary_path).to_lowercase());

    let mut out = Vec::new();
    for folder in folders {
        let folder_windows =
            windows || is_windows_drive_path(&folder.path) || is_windows_unc_path(&folder.path);
        let path = normalize_workspace_path_on(&folder.path, folder_windows)?;
        let key = workspace_path_key_on(&path, folder_windows);
        if !seen_paths.insert(key) {
            continue;
        }
        if out.len() >= MAX_ADDITIONAL_FOLDERS {
            return Err(format!(
                "A workspace can have at most {MAX_ADDITIONAL_FOLDERS} additional folders."
            ));
        }
        let requested_alias = match folder.alias.as_deref() {
            Some(alias) => normalize_alias(alias)?,
            None => None,
        };
        let desired = requested_alias
            .clone()
            .unwrap_or_else(|| default_folder_alias(&path));
        let unique = assign_unique_alias(&desired, &mut seen_aliases);
        // Preserve explicit alias when given, or store the disambiguated alias if it differs
        // from the default so saved workspaces have stable `@alias/...` names.
        let stored_alias = if requested_alias.is_some() || unique != default_folder_alias(&path) {
            Some(unique)
        } else {
            None
        };
        out.push(WorkspaceFolder {
            path,
            alias: stored_alias,
        });
    }
    Ok(out)
}

/// Computes unique display/mention aliases for `[primary, ...additional]` in order.
pub fn workspace_aliases_for(
    primary_path: &str,
    additional: &[WorkspaceFolder],
) -> Vec<(String, String, bool)> {
    let mut taken = HashSet::new();
    let primary_alias = assign_unique_alias(&default_folder_alias(primary_path), &mut taken);
    let mut out = Vec::with_capacity(1 + additional.len());
    out.push((primary_alias, primary_path.to_owned(), true));
    for folder in additional {
        let desired = folder
            .alias
            .as_deref()
            .filter(|a| !a.trim().is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| default_folder_alias(&folder.path));
        let alias = assign_unique_alias(&desired, &mut taken);
        out.push((alias, folder.path.clone(), false));
    }
    out
}

/// Parses the nullable `projects.additional_folders` JSON column cleanly.
pub fn parse_additional_folders_json(raw: &str) -> Option<Vec<WorkspaceFolder>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    let parsed: Vec<WorkspaceFolder> = serde_json::from_str(trimmed).ok()?;
    Some(parsed)
}

/// Serializes `additional_folders` for storage (`None` when empty so single-folder rows stay NULL).
pub fn serialize_additional_folders_json(
    folders: &[WorkspaceFolder],
) -> Result<Option<String>, String> {
    if folders.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(folders)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// Joins a relative `/` path onto an absolute workspace root path without losing Windows drive
/// letters or inserting mixed separators.
pub fn join_root_relative(root: &Path, relative: &str) -> Option<PathBuf> {
    let rel = relative.trim_matches(['/', '\\']);
    if rel.is_empty() {
        return Some(root.to_path_buf());
    }
    let root_text = root.to_string_lossy();
    let use_windows_sep =
        cfg!(windows) || is_windows_drive_path(&root_text) || is_windows_unc_path(&root_text);
    let mut parts = Vec::new();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains('\0') {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Some(root.to_path_buf());
    }
    if use_windows_sep {
        let base = strip_verbatim_on(&root_text, true).replace('/', r"\");
        let base_trimmed = base.trim_end_matches('\\');
        Some(PathBuf::from(format!(r"{base_trimmed}\{}", parts.join(r"\"))))
    } else {
        let base = root_text.trim_end_matches('/');
        if base.is_empty() {
            Some(PathBuf::from(format!("/{}", parts.join("/"))))
        } else {
            Some(PathBuf::from(format!("{base}/{}", parts.join("/"))))
        }
    }
}

fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Formats a structured `<workspace_roots>` block listing every active root path (using each
/// session's isolated worktree path when active for that Git root).
pub fn format_workspace_roots_block(roots: &[ResolvedRoot]) -> String {
    if roots.len() <= 1 {
        return String::new();
    }
    let mut out = String::from("<workspace_roots>\n");
    out.push_str("This project spans multiple independent workspace root folders. You are authorized to read and write within all of the directories listed below:\n");
    for root in roots {
        let role = if root.is_primary { "primary" } else { "additional" };
        let alias = escape_xml_attr(&root.alias);
        let path_text = escape_xml_attr(&display_root_path(&root.path));
        if root.is_worktree {
            out.push_str(&format!(
                "- alias=\"{alias}\" role=\"{role}\" worktree=\"true\" path=\"{path_text}\"\n"
            ));
        } else {
            out.push_str(&format!(
                "- alias=\"{alias}\" role=\"{role}\" path=\"{path_text}\"\n"
            ));
        }
    }
    out.push_str("</workspace_roots>");
    out
}

/// Cleans a root `Path` for harness display and CLI flags (strips Windows verbatim prefix).
pub fn display_root_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let windows = cfg!(windows) || is_windows_drive_path(&text) || is_windows_unc_path(&text);
    if windows {
        strip_verbatim_on(&text, true)
    } else {
        text.into_owned()
    }
}

/// Safely expands `@<alias>/<relative>` and `@"<alias>/<relative>"` mentions into clean absolute
/// paths when dispatching a prompt to a harness.
///
/// Safety guarantees:
/// - Only active when the workspace has more than one root folder.
/// - Skips fenced code blocks (`` ``` `` / `~~~`) and inline code spans (`` `...` ``).
/// - Requires a word boundary before `@` (start of text or whitespace / `(`, `[`, `{`), so emails
///   (`user@domain/path`) and mid-word symbols are never touched.
/// - Only expands when `<alias>` matches a registered workspace root alias followed immediately by
///   `/` (so decorators, npm scopes like `@tauri-apps/api`, and plain mentions stay verbatim).
/// - Rejects `..` path traversal segments (leaves the token verbatim).
/// - Resolves against `root.path` (which is the active task worktree when isolated).
pub fn resolve_workspace_mentions(text: &str, roots: &[ResolvedRoot]) -> String {
    if roots.len() <= 1 || !text.contains('@') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0usize;
    let mut line_start = true;
    let mut fence: Option<(char, usize)> = None;
    let mut inline_ticks: Option<usize> = None;

    while i < chars.len() {
        let (byte_idx, ch) = chars[i];

        // Track fenced code blocks at the start of a line (up to 3 leading spaces).
        if line_start && inline_ticks.is_none() {
            let mut j = i;
            let mut spaces = 0usize;
            while j < chars.len() && chars[j].1 == ' ' && spaces < 3 {
                j += 1;
                spaces += 1;
            }
            if j < chars.len() && (chars[j].1 == '`' || chars[j].1 == '~') {
                let mark = chars[j].1;
                let mut k = j;
                while k < chars.len() && chars[k].1 == mark {
                    k += 1;
                }
                let run = k - j;
                if run >= 3 {
                    if let Some((open_mark, open_len)) = fence {
                        if mark == open_mark && run >= open_len {
                            let mut tail = k;
                            while tail < chars.len() && chars[tail].1 != '\n' && chars[tail].1.is_whitespace() {
                                tail += 1;
                            }
                            if tail == chars.len() || chars[tail].1 == '\n' {
                                fence = None;
                            }
                        }
                    } else {
                        fence = Some((mark, run));
                    }
                    let end_byte = chars.get(k).map_or(text.len(), |&(b, _)| b);
                    out.push_str(&text[byte_idx..end_byte]);
                    i = k;
                    line_start = false;
                    continue;
                }
            }
        }

        if fence.is_some() {
            out.push(ch);
            line_start = ch == '\n';
            i += 1;
            continue;
        }

        // Track inline code spans (`...`, ``...``).
        if ch == '`' {
            let mut k = i;
            while k < chars.len() && chars[k].1 == '`' {
                k += 1;
            }
            let run = k - i;
            match inline_ticks {
                None => inline_ticks = Some(run),
                Some(open_len) if run == open_len => inline_ticks = None,
                _ => {}
            }
            let end_byte = chars.get(k).map_or(text.len(), |&(b, _)| b);
            out.push_str(&text[byte_idx..end_byte]);
            i = k;
            line_start = false;
            continue;
        }

        if inline_ticks.is_some() {
            out.push(ch);
            line_start = ch == '\n';
            i += 1;
            continue;
        }

        // Check `@` mention boundary.
        let at_boundary = i == 0
            || matches!(
                chars[i - 1].1,
                c if c.is_whitespace() || matches!(c, '(' | '[' | '{')
            );
        if ch == '@' && at_boundary {
            if let Some((expanded, consumed_to)) = try_expand_mention(text, &chars, i, roots) {
                out.push_str(&expanded);
                i = consumed_to;
                line_start = false;
                continue;
            }
        }

        out.push(ch);
        line_start = ch == '\n';
        i += 1;
    }
    out
}

fn try_expand_mention(
    text: &str,
    chars: &[(usize, char)],
    at_index: usize,
    roots: &[ResolvedRoot],
) -> Option<(String, usize)> {
    let start = at_index + 1;
    if start >= chars.len() {
        return None;
    }
    let first = chars[start].1;
    let (inner, end_index) = if first == '"' || first == '\u{201C}' {
        let close = if first == '"' { '"' } else { '\u{201D}' };
        let mut j = start + 1;
        while j < chars.len() && chars[j].1 != close && chars[j].1 != '\n' {
            j += 1;
        }
        if j >= chars.len() || chars[j].1 != close {
            return None;
        }
        let s = chars[start + 1].0;
        let e = chars[j].0;
        (&text[s..e], j + 1)
    } else {
        let mut j = start;
        while j < chars.len() {
            let c = chars[j].1;
            if c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\u{201C}' | '\u{201D}' | '@' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
                )
            {
                break;
            }
            j += 1;
        }
        if j == start {
            return None;
        }
        let s = chars[start].0;
        let e = chars.get(j).map_or(text.len(), |&(b, _)| b);
        (&text[s..e], j)
    };

    // Require `<alias>/<relative>` (must contain `/` so bare `@alias` is never rewritten).
    let (alias, rel) = inner.split_once('/')?;
    let alias_low = alias.to_lowercase();
    let root = roots
        .iter()
        .find(|r| r.alias.to_lowercase() == alias_low)?;

    // Leave trailing sentence punctuation untouched for unquoted tokens if needed only on exact
    // cases — keep `.` valid for dotfiles/extensions.
    let joined = join_root_relative(&root.path, rel)?;
    let rendered = display_root_path(&joined);
    if rendered.chars().any(char::is_whitespace) {
        Some((format!("\"{rendered}\""), end_index))
    } else {
        Some((rendered, end_index))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_roots() -> Vec<ResolvedRoot> {
        vec![
            ResolvedRoot {
                key: "/work/frontend".into(),
                alias: "frontend".into(),
                path: PathBuf::from("/work/frontend-wt/task-1"),
                base_path: PathBuf::from("/work/frontend"),
                is_primary: true,
                is_worktree: true,
                worktree_branch: Some("pandacode/task-1".into()),
            },
            ResolvedRoot {
                key: "/work/backend".into(),
                alias: "backend".into(),
                path: PathBuf::from("/work/backend-wt/task-1"),
                base_path: PathBuf::from("/work/backend"),
                is_primary: false,
                is_worktree: true,
                worktree_branch: Some("pandacode/task-1".into()),
            },
            ResolvedRoot {
                key: "/work/docs".into(),
                alias: "docs".into(),
                path: PathBuf::from("/work/docs"),
                base_path: PathBuf::from("/work/docs"),
                is_primary: false,
                is_worktree: false,
                worktree_branch: None,
            },
        ]
    }

    #[test]
    fn legacy_single_folder_project_json_deserializes_with_empty_additional_folders() {
        let legacy = r#"{"id":"p1","name":"app","path":"/repo/app"}"#;
        let project: crate::storage::Project = serde_json::from_str(legacy).unwrap();
        assert_eq!(project.id, "p1");
        assert_eq!(project.name, "app");
        assert_eq!(project.path, "/repo/app");
        assert!(project.display_name.is_none());
        assert_eq!(project.added_order, 0);
        assert!(project.additional_folders.is_empty());

        // Single-folder serialization omits `additionalFolders` for backwards compatibility.
        let encoded = serde_json::to_value(&project).unwrap();
        assert!(encoded.get("additionalFolders").is_none());
    }

    #[test]
    fn cross_drive_windows_path_normalization_and_dedup() {
        let folders = vec![
            WorkspaceFolder { path: r"c:/repo-a/".into(), alias: None },
            WorkspaceFolder { path: r"\\?\C:\REPO-A".into(), alias: None },
            WorkspaceFolder { path: r"d:/repo-b///".into(), alias: Some("api".into()) },
            WorkspaceFolder { path: r"\\?\D:\Repo-B\".into(), alias: Some("dup".into()) },
            WorkspaceFolder { path: r"\\?\UNC\server\share\docs\".into(), alias: None },
        ];
        let normalized = normalize_additional_folders_on(r"C:\repo-a", folders, true).unwrap();
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0].path, r"D:\repo-b");
        assert_eq!(normalized[0].alias.as_deref(), Some("api"));
        assert_eq!(normalized[1].path, r"\\server\share\docs");
        assert!(normalized[1].alias.is_none());
    }

    #[test]
    fn windows_drive_root_and_join_do_not_corrupt_paths() {
        assert_eq!(normalize_workspace_path_on(r"c:\", true).unwrap(), r"C:\");
        assert_eq!(normalize_workspace_path_on("d:/", true).unwrap(), r"D:\");
        let joined = join_root_relative(Path::new(r"D:\repo-b"), "api/routes.ts").unwrap();
        assert_eq!(joined, PathBuf::from(r"D:\repo-b\api\routes.ts"));
        let root_joined = join_root_relative(Path::new(r"C:\"), "src/main.ts").unwrap();
        assert_eq!(root_joined, PathBuf::from(r"C:\src\main.ts"));
    }

    #[test]
    fn posix_normalization_and_alias_collision_suffixes() {
        let folders = vec![
            WorkspaceFolder { path: "/a/web/".into(), alias: None },
            WorkspaceFolder { path: "/b//web".into(), alias: None },
            WorkspaceFolder { path: "/a/web".into(), alias: None },
        ];
        let normalized = normalize_additional_folders_on("/root/web", folders, false).unwrap();
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0].path, "/a/web");
        assert_eq!(normalized[0].alias.as_deref(), Some("web-2"));
        assert_eq!(normalized[1].path, "/b/web");
        assert_eq!(normalized[1].alias.as_deref(), Some("web-3"));
    }

    #[test]
    fn format_workspace_roots_block_lists_effective_worktree_paths() {
        let block = format_workspace_roots_block(&test_roots());
        assert!(block.starts_with("<workspace_roots>\n"));
        assert!(block.ends_with("</workspace_roots>"));
        assert!(block.contains(r#"alias="frontend" role="primary" worktree="true" path="/work/frontend-wt/task-1""#));
        assert!(block.contains(r#"alias="backend" role="additional" worktree="true" path="/work/backend-wt/task-1""#));
        assert!(block.contains(r#"alias="docs" role="additional" path="/work/docs""#));
        assert!(format_workspace_roots_block(&test_roots()[..1]).is_empty());
    }

    #[test]
    fn resolve_workspace_mentions_expands_only_safe_registered_aliases() {
        let roots = test_roots();
        let input = concat!(
            "Check @frontend/src/App.tsx and @backend/api/routes.ts plus @\"docs/My Spec.md\".\n",
            "Keep @tauri-apps/api, user@frontend/file, @frontend, @unknown/a.ts, and @frontend/../../etc/passwd.\n",
            "Inline `@frontend/src/ignored.ts` stays literal.\n",
            "```ts\nconst x = '@backend/api/ignored.ts';\n```\n",
            "After fence: (@docs/guide.md)"
        );
        let expanded = resolve_workspace_mentions(input, &roots);
        assert!(expanded.contains("/work/frontend-wt/task-1/src/App.tsx"));
        assert!(expanded.contains("/work/backend-wt/task-1/api/routes.ts"));
        assert!(expanded.contains("\"/work/docs/My Spec.md\""));
        assert!(expanded.contains("(/work/docs/guide.md)"));
        // Unrelated or unsafe tokens remain untouched.
        assert!(expanded.contains("@tauri-apps/api"));
        assert!(expanded.contains("user@frontend/file"));
        assert!(expanded.contains(" @frontend,"));
        assert!(expanded.contains("@unknown/a.ts"));
        assert!(expanded.contains("@frontend/../../etc/passwd"));
        assert!(expanded.contains("`@frontend/src/ignored.ts`"));
        assert!(expanded.contains("'@backend/api/ignored.ts'"));
    }

    #[test]
    fn resolve_workspace_mentions_handles_windows_drive_roots() {
        let roots = vec![
            ResolvedRoot {
                key: r"c:\repo-a".into(),
                alias: "repo-a".into(),
                path: PathBuf::from(r"C:\repo-a"),
                base_path: PathBuf::from(r"C:\repo-a"),
                is_primary: true,
                is_worktree: false,
                worktree_branch: None,
            },
            ResolvedRoot {
                key: r"d:\repo-b".into(),
                alias: "repo-b".into(),
                path: PathBuf::from(r"D:\repo-b"),
                base_path: PathBuf::from(r"D:\repo-b"),
                is_primary: false,
                is_worktree: false,
                worktree_branch: None,
            },
        ];
        assert_eq!(
            resolve_workspace_mentions("Compare @repo-a/src/a.ts with @repo-b/src/b.ts", &roots),
            r"Compare C:\repo-a\src\a.ts with D:\repo-b\src\b.ts"
        );
    }

    #[test]
    fn sqlite_storage_persists_additional_folders_and_session_worktrees_at_v37() {
        let dir = std::env::temp_dir().join(format!("pandacode-mf-test-{}", crate::storage::id()));
        let primary = dir.join("frontend");
        let secondary = dir.join("backend");
        let docs = dir.join("docs");
        let wt_primary = dir.join("frontend-wt");
        let wt_secondary = dir.join("backend-wt");
        for p in [&primary, &secondary, &docs, &wt_primary, &wt_secondary] {
            std::fs::create_dir_all(p).unwrap();
        }
        let store = crate::storage::Store::open(&dir.join("db.sqlite")).unwrap();
        let version: i64 = store
            .db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, crate::storage::SCHEMA_VERSION);
        assert_eq!(version, 37);

        let project = store.add_project(&primary).unwrap();
        assert!(project.additional_folders.is_empty());
        let updated = store
            .set_project_additional_folders(
                &project.id,
                &[
                    WorkspaceFolder { path: secondary.to_string_lossy().into_owned(), alias: Some("api".into()) },
                    WorkspaceFolder { path: docs.to_string_lossy().into_owned(), alias: None },
                ],
            )
            .unwrap();
        assert_eq!(updated.additional_folders.len(), 2);

        let session = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        // Without worktrees, all roots resolve to their base folders.
        let plain_roots = store.resolved_workspace_roots(&project.id, Some(&session.id)).unwrap();
        assert_eq!(plain_roots.len(), 3);
        assert_eq!(plain_roots[1].alias, "api");
        assert!(!plain_roots[1].is_worktree);

        // With per-repo worktrees on primary + secondary (docs remains plain), roots resolve worktrees.
        store
            .set_session_worktree(&session.id, &project.path, &wt_primary.to_string_lossy(), Some("pandacode/feat"))
            .unwrap();
        store
            .set_session_worktree(&session.id, &secondary.to_string_lossy(), &wt_secondary.to_string_lossy(), Some("pandacode/feat"))
            .unwrap();
        let wt_roots = store.resolved_workspace_roots(&project.id, Some(&session.id)).unwrap();
        assert!(wt_roots[0].is_worktree);
        assert_eq!(wt_roots[0].path, wt_primary);
        assert!(wt_roots[1].is_worktree);
        assert_eq!(wt_roots[1].path, wt_secondary);
        assert!(!wt_roots[2].is_worktree);
        assert_eq!(wt_roots[2].path, docs);

        let expanded = resolve_workspace_mentions("Edit @frontend/src/App.tsx, @api/main.rs, and @docs/README.md", &wt_roots);
        assert!(expanded.contains(&wt_primary.join("src/App.tsx").to_string_lossy().into_owned()));
        assert!(expanded.contains(&wt_secondary.join("main.rs").to_string_lossy().into_owned()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn relink_worktree_tagging_attachability_escaping_and_multi_search_regressions() {
        let dir = std::env::temp_dir().join(format!("pandacode-mf-reg-{}", crate::storage::id()));
        let primary = dir.join("primary");
        let moved_primary = dir.join("primary-moved");
        let secondary = dir.join("docs");
        let wt1 = dir.join("wt-p1");
        let wt2 = dir.join("wt-p2");
        let wt_sec = dir.join("wt-sec");
        for p in [&primary, &moved_primary, &secondary, &wt1, &wt2, &wt_sec] {
            std::fs::create_dir_all(p).unwrap();
        }
        // Create a subdirectory named `docs/` inside `primary` to test alias-prefix shadowing.
        std::fs::create_dir_all(primary.join("docs")).unwrap();
        std::fs::write(primary.join("docs/guide.md"), "needle\n".repeat(1200)).unwrap();
        std::fs::write(secondary.join("notes.md"), "needle\n".repeat(1200)).unwrap();

        let store = crate::storage::Store::open(&dir.join("db.sqlite")).unwrap();
        let project = store.add_project(&primary).unwrap();
        store
            .set_project_additional_folders(
                &project.id,
                &[WorkspaceFolder {
                    path: secondary.to_string_lossy().into_owned(),
                    alias: None,
                }],
            )
            .unwrap();
        let s1 = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        let s2 = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        let s_sec_only = store.create_session(&project.id, "codex", "default", "ask").unwrap();
        store.set_session_worktree(&s1.id, &project.path, &wt1.to_string_lossy(), Some("b1")).unwrap();
        store.set_session_worktree(&s2.id, &project.path, &wt2.to_string_lossy(), Some("b2")).unwrap();
        store
            .set_session_worktree(&s_sec_only.id, &secondary.to_string_lossy(), &wt_sec.to_string_lossy(), Some("bs"))
            .unwrap();

        // Secondary-only worktree task is no longer attachable even with sessions.worktree_path = NULL.
        assert!(!store.worktree_attachable(&s_sec_only.id).unwrap());

        // project_all_worktrees accurately flags both primary worktrees and keeps secondary distinct.
        let all_wts = store.project_all_worktrees(&project.id).unwrap();
        assert_eq!(all_wts.iter().filter(|(_, _, is_primary)| *is_primary).count(), 2);
        assert_eq!(all_wts.iter().filter(|(_, _, is_primary)| !*is_primary).count(), 1);

        // Relinking onto an existing additional folder is rejected.
        let chats = dir.join("chats");
        let sec_canon = secondary.canonicalize().unwrap();
        assert!(store.relink_canonical_project(&project.id, &sec_canon, &chats).is_err());

        // Relinking primary updates matching session_worktrees.folder_path rows.
        let moved_canon = moved_primary.canonicalize().unwrap();
        let relinked = store.relink_canonical_project(&project.id, &moved_canon, &chats).unwrap();
        let expected_key = workspace_path_key(&relinked.path);
        for sid in [&s1.id, &s2.id] {
            let rows = store.session_worktrees(sid).unwrap();
            assert_eq!(workspace_path_key(&rows[0].folder_path), expected_key);
        }
        assert_eq!(
            workspace_path_key(&store.session_worktrees(&s_sec_only.id).unwrap()[0].folder_path),
            workspace_path_key(&secondary.to_string_lossy())
        );

        // format_workspace_roots_block escapes XML attribute metacharacters.
        let block = format_workspace_roots_block(&[
            ResolvedRoot {
                key: "/a".into(),
                alias: "a&b".into(),
                path: PathBuf::from("/work/a\"<b&c>"),
                base_path: PathBuf::from("/work/a\"<b&c>"),
                is_primary: true,
                is_worktree: false,
                worktree_branch: None,
            },
            ResolvedRoot {
                key: "/b".into(),
                alias: "b".into(),
                path: PathBuf::from("/work/b"),
                base_path: PathBuf::from("/work/b"),
                is_primary: false,
                is_worktree: false,
                worktree_branch: None,
            },
        ]);
        assert!(block.contains("alias=\"a&amp;b\""));
        assert!(block.contains("path=\"/work/a&quot;&lt;b&amp;c&gt;\""));

        // search_files_multi still surfaces primary/docs/guide.md when another root is aliased `docs`.
        let roots = vec![
            (primary.to_string_lossy().into_owned(), "primary".into(), primary.clone()),
            (secondary.to_string_lossy().into_owned(), "docs".into(), secondary.clone()),
        ];
        let hits = crate::workspace::search_files_multi(&roots, "docs/guide".into(), Some(20)).unwrap();
        assert!(hits.iter().any(|e| e.root_alias.as_deref() == Some("primary") && e.path == "docs/guide.md"));

        // search_text_multi caps total matches at MAX_MATCHES (2000).
        let text_hits = crate::workspace::search_text_multi(&roots, "needle", false, false, false).unwrap();
        let total_matches: usize = text_hits.files.iter().map(|f| f.matches.len()).sum();
        assert_eq!(total_matches, 2000);
        assert!(text_hits.truncated);

        // Case-insensitive alias expansion matches search_files_multi and parseAttachedFile.
        let ci_roots = vec![
            ResolvedRoot {
                key: "/work/frontend".into(),
                alias: "Frontend".into(),
                path: PathBuf::from("/work/frontend"),
                base_path: PathBuf::from("/work/frontend"),
                is_primary: true,
                is_worktree: false,
                worktree_branch: None,
            },
            ResolvedRoot {
                key: "/work/api".into(),
                alias: "API".into(),
                path: PathBuf::from("/work/api"),
                base_path: PathBuf::from("/work/api"),
                is_primary: false,
                is_worktree: false,
                worktree_branch: None,
            },
        ];
        assert_eq!(
            resolve_workspace_mentions("Read @api/routes.ts", &ci_roots),
            "Read /work/api/routes.ts"
        );

        // delete_project_folder_worktrees clears removed secondary folder bindings cleanly.
        let sec_key = workspace_path_key(&secondary.to_string_lossy());
        store
            .delete_project_folder_worktrees(&project.id, &[sec_key])
            .unwrap();
        assert!(store.session_worktrees(&s_sec_only.id).unwrap().is_empty());
        assert!(store.worktree_attachable(&s_sec_only.id).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
