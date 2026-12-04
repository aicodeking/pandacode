//! The registered worktrees of a repository, read from `git worktree list --porcelain`, and
//! the scan for linked worktrees nested inside a checkout before it is removed.
use super::{checked, git_path, Gate};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub(super) struct WorktreeEntry {
    pub(super) path: PathBuf,
    pub(super) branch: Option<String>,
    pub(super) prunable: bool,
}

impl WorktreeEntry {
    pub(super) fn matches_path(&self, path: &Path, resolved: &Path) -> bool {
        git_path(&self.path) == git_path(path) || crate::path_match::resolve_path(&self.path) == resolved
    }
}

pub(super) fn worktree_entries(gate: &Gate, root: &Path) -> Result<Vec<WorktreeEntry>, String> {
    const LIMIT: usize = 256 * 1024;
    // NUL records preserve paths containing newlines and avoid Git's quoting.
    let output = gate.git(root, &["worktree", "list", "--porcelain", "-z"], LIMIT)?;
    let legacy = !output.status.success() && is_worktree_list_z_unsupported(&output.stderr.bytes);
    let output = checked(if legacy {
        gate.git(root, &["worktree", "list", "--porcelain"], LIMIT)?
    } else {
        output
    })?;
    if output.truncated {
        return Err("The Git worktree list is too large to read safely.".into());
    }
    if legacy {
        parse_worktree_porcelain_lines(&output.bytes)
    } else {
        parse_worktree_porcelain_z(&output.bytes)
    }
}

pub(super) fn is_worktree_list_z_unsupported(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr)
        .to_ascii_lowercase()
        .lines()
        .any(|line| {
            let line = line.trim_start();
            if line == "usage: git worktree list" || line.starts_with("usage: git worktree list ") {
                return true;
            }
            let error = line.strip_prefix("error: ").unwrap_or(line);
            error
                .strip_prefix("unknown switch ")
                .or_else(|| error.strip_prefix("unknown option "))
                .and_then(|option| option.split_ascii_whitespace().next())
                .is_some_and(|option| matches!(option.trim_matches(['\'', '"', '`']), "z" | "-z"))
        })
}

pub(super) fn parse_worktree_porcelain_z(bytes: &[u8]) -> Result<Vec<WorktreeEntry>, String> {
    parse_worktree_porcelain(bytes.split(|&byte| byte == 0), false)
}

pub(super) fn parse_worktree_porcelain_lines(bytes: &[u8]) -> Result<Vec<WorktreeEntry>, String> {
    let crlf = bytes.ends_with(b"\r\n");
    let lines = bytes.split(|&byte| byte == b'\n').map(|line| {
        if crlf {
            line.strip_suffix(b"\r").unwrap_or(line)
        } else {
            line
        }
    });
    parse_worktree_porcelain(lines, true)
}

fn parse_worktree_porcelain<'a>(
    mut lines: impl Iterator<Item = &'a [u8]>,
    line_oriented: bool,
) -> Result<Vec<WorktreeEntry>, String> {
    const MALFORMED: &str = "Malformed Git worktree list.";
    let mut entries = Vec::new();
    while let Some(line) = lines.find(|line| !line.is_empty()) {
        let listed = line.strip_prefix(b"worktree ").ok_or(MALFORMED)?;
        let decoded;
        let listed = if line_oriented && listed.starts_with(b"\"") {
            decoded = unquote_worktree_path(listed)?;
            decoded.as_slice()
        } else {
            listed
        };
        if listed.is_empty() || listed.contains(&0) {
            return Err(MALFORMED.into());
        }
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(std::ffi::OsStr::from_bytes(listed))
        };
        #[cfg(not(unix))]
        let path =
            PathBuf::from(std::str::from_utf8(listed).map_err(|_| "Worktree path is not UTF-8")?);
        let mut entry = WorktreeEntry {
            path,
            branch: None,
            prunable: false,
        };
        let mut fields = lines.by_ref().take_while(|line| !line.is_empty());
        // Older Git emits paths verbatim; reject a newline that looks like an unexpected field.
        if line_oriented
            && !fields
                .next()
                .is_some_and(|line| line == b"bare" || line.starts_with(b"HEAD "))
        {
            return Err(MALFORMED.into());
        }
        for line in fields {
            if let Some(reference) = line.strip_prefix(b"branch ") {
                let reference = String::from_utf8_lossy(reference);
                entry.branch = Some(
                    reference
                        .strip_prefix("refs/heads/")
                        .unwrap_or(&reference)
                        .to_string(),
                );
            } else if line == b"prunable" || line.starts_with(b"prunable ") {
                entry.prunable = true;
            } else if line_oriented
                && line != b"detached"
                && line != b"locked"
                && !line.starts_with(b"locked ")
            {
                return Err(MALFORMED.into());
            }
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn unquote_worktree_path(path: &[u8]) -> Result<Vec<u8>, &'static str> {
    const MALFORMED: &str = "Malformed quoted path in the Git worktree list.";
    let quoted = path
        .strip_prefix(b"\"")
        .and_then(|path| path.strip_suffix(b"\""))
        .ok_or(MALFORMED)?;
    let mut bytes = quoted.iter().copied();
    let mut path = Vec::with_capacity(quoted.len());
    while let Some(byte) = bytes.next() {
        let byte = match byte {
            b'"' => return Err(MALFORMED),
            b'\\' => match bytes.next().ok_or(MALFORMED)? {
                byte @ (b'"' | b'\\') => byte,
                b'a' => 0x07,
                b'b' => 0x08,
                b't' => b'\t',
                b'n' => b'\n',
                b'v' => 0x0b,
                b'f' => 0x0c,
                b'r' => b'\r',
                first @ b'0'..=b'3' => {
                    let mut value = first - b'0';
                    for _ in 0..2 {
                        let digit = bytes
                            .next()
                            .filter(|digit| (b'0'..=b'7').contains(digit))
                            .ok_or(MALFORMED)?;
                        value = value * 8 + (digit - b'0');
                    }
                    value
                }
                _ => return Err(MALFORMED),
            },
            byte => byte,
        };
        path.push(byte);
    }
    Ok(path)
}

/// The registered entry for a checkout, including one whose folder is gone.
pub(super) fn worktree_entry(gate: &Gate, root: &Path, path: &Path) -> Result<Option<WorktreeEntry>, String> {
    let resolved = crate::path_match::resolve_path(path);
    Ok(worktree_entries(gate, root)?.into_iter().find(|entry| entry.matches_path(path, &resolved)))
}

/// The Git registry only sees linked worktrees of the same repository.
pub(super) fn contains_nested_linked_worktree(root: &Path) -> Result<bool, String> {
    let inspect_error = |path: &Path, error: &dyn std::fmt::Display| {
        format!(
            "Could not inspect {} for nested worktrees: {error}",
            path.display()
        )
    };
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if dir != root
            && crate::claude_roots::inspect_linked_worktree_root(&dir)
                .map_err(|error| inspect_error(&dir.join(".git"), &error))?
        {
            return Ok(true);
        }
        for entry in fs::read_dir(&dir).map_err(|error| inspect_error(&dir, &error))? {
            let entry = entry.map_err(|error| inspect_error(&dir, &error))?;
            let kind = entry
                .file_type()
                .map_err(|error| inspect_error(&entry.path(), &error))?;
            if !kind.is_symlink()
                && kind.is_dir()
                && !entry.file_name().eq_ignore_ascii_case(".git")
            {
                pending.push(entry.path());
            }
        }
    }
    Ok(false)
}
