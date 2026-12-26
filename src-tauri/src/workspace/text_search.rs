//! Find-in-files for the inspector's Search view: a bounded, ignore-aware walk
//! that returns matching lines with highlight ranges in UTF-16 units for the UI.
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_MATCHES: usize = 2_000;
const MAX_FILES: usize = 50_000;
const MAX_ENTRIES: usize = 200_000;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const PREVIEW_CHARS: usize = 300;
const CONTEXT_BEFORE: usize = 40;
const DEADLINE: Duration = Duration::from_secs(5);

/// A new search in a folder supersedes the one still walking it; the UI only shows the latest query.
fn generations() -> std::sync::MutexGuard<'static, HashMap<PathBuf, u64>> {
    static LATEST: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
    LATEST.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextMatch {
    pub line: usize,
    pub text: String,
    pub ranges: Vec<[usize; 2]>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFileMatches {
    pub path: String,
    pub matches: Vec<TextMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_alias: Option<String>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSearchResult {
    pub files: Vec<TextFileMatches>,
    pub truncated: bool,
}

pub fn search_text(
    root: &Path,
    query: &str,
    match_case: bool,
    whole_word: bool,
    regex: bool,
) -> Result<TextSearchResult, String> {
    search_text_with(root, query, match_case, whole_word, regex, false, |_| true)
}

/// Runs [`search_text`] across multiple workspace roots, tagging matches with `root` and
/// `root_alias` when there is more than one root.
pub fn search_text_multi(
    roots: &[(String, String, PathBuf)],
    query: &str,
    match_case: bool,
    whole_word: bool,
    regex: bool,
) -> Result<TextSearchResult, String> {
    if roots.is_empty() {
        return Ok(TextSearchResult { files: Vec::new(), truncated: false });
    }
    if roots.len() == 1 {
        return search_text(&roots[0].2, query, match_case, whole_word, regex);
    }
    let mut files = Vec::new();
    let mut truncated = false;
    let mut total = 0usize;
    let mut first_error = None;
    let mut any_ok = false;
    for (key, alias, path) in roots {
        match search_text(path, query, match_case, whole_word, regex) {
            Ok(mut result) => {
                any_ok = true;
                truncated |= result.truncated;
                for mut file in result.files.drain(..) {
                    if total >= MAX_MATCHES {
                        truncated = true;
                        break;
                    }
                    let remaining = MAX_MATCHES - total;
                    if file.matches.len() > remaining {
                        file.matches.truncate(remaining);
                        truncated = true;
                    }
                    total += file.matches.len();
                    file.root = Some(key.clone());
                    file.root_alias = Some(alias.clone());
                    files.push(file);
                }
            }
            Err(err) => {
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
        }
        if total >= MAX_MATCHES {
            break;
        }
    }
    if !any_ok {
        if let Some(err) = first_error {
            return Err(err);
        }
    }
    files.sort_by(|a, b| a.root_alias.cmp(&b.root_alias).then(a.path.cmp(&b.path)));
    Ok(TextSearchResult { files, truncated })
}

/// [`search_text`] for a phone (`files.grep`): files with more than one hard link are never
/// read, as `files.read` refuses them (docs/remote-access.md, "No hard-linked files"), and
/// `allow_path` filters out `.git` and secret paths before any file is opened.
pub fn search_text_for_phone(
    root: &Path,
    query: &str,
    match_case: bool,
    whole_word: bool,
    regex: bool,
    allow_path: impl Fn(&str) -> bool,
) -> Result<TextSearchResult, String> {
    search_text_with(root, query, match_case, whole_word, regex, true, allow_path)
}

fn search_text_with(
    root: &Path,
    query: &str,
    match_case: bool,
    whole_word: bool,
    regex: bool,
    skip_links: bool,
    allow_path: impl Fn(&str) -> bool,
) -> Result<TextSearchResult, String> {
    if query.is_empty() || query.len() > 512 || query.contains('\0') {
        return Err("Search text must be 1 to 512 bytes and contain no null characters.".into());
    }
    let pattern = if regex { query.to_owned() } else { regex::escape(query) };
    let pattern = if !whole_word {
        pattern
    } else if regex {
        format!(r"\b(?:{pattern})\b")
    } else {
        // Like VS Code, a literal edge that is not a word character needs no boundary (`@foo`, `foo()`).
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let before = if word(query.chars().next()) { r"\b" } else { "" };
        let after = if word(query.chars().next_back()) { r"\b" } else { "" };
        format!("{before}{pattern}{after}")
    };
    let matcher = regex::RegexBuilder::new(&pattern)
        .case_insensitive(!match_case)
        .size_limit(1 << 20)
        .build()
        .map_err(|error| format!("Invalid regular expression: {error}"))?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    if !root.is_dir() {
        return Err("Project folder is unavailable.".into());
    }
    #[cfg(unix)]
    let pinned_root = crate::checkout::with_any_mount(|| crate::checkout::open_checkout_dir(&root))?;
    let in_repo = root.ancestors().any(|path| path.join(".git").exists());
    let walker = ignore::WalkBuilder::new(&root)
        .hidden(false)
        .require_git(in_repo)
        .max_depth(Some(48))
        .filter_entry(|entry| {
            !super::file_search::excluded(entry.file_name(), entry.file_type().is_some_and(|t| t.is_dir()))
        })
        .build();
    let generation = {
        let mut latest = generations();
        let next = latest.get(&root).copied().unwrap_or(0) + 1;
        latest.insert(root.clone(), next);
        next
    };
    let started = Instant::now();
    let (mut files, mut total, mut scanned, mut entries, mut bytes_read) = (Vec::<TextFileMatches>::new(), 0, 0, 0usize, 0u64);
    for entry in walker.flatten() {
        // Directories count too, so a huge tree of empty folders still stops.
        if generations().get(&root) != Some(&generation) {
            return Err("Search was replaced by a newer one.".into());
        }
        entries += 1;
        if entries > MAX_ENTRIES || started.elapsed() > DEADLINE {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            return Ok(TextSearchResult { files, truncated: true });
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        // Names that are not valid Unicode could not be reopened from the UI.
        let Ok(rel_path) = entry.path().strip_prefix(&root) else {
            continue;
        };
        let Some(rel_str) = rel_path.to_str() else {
            continue;
        };
        #[cfg(windows)]
        let rel_normalized: std::borrow::Cow<'_, str> =
            std::borrow::Cow::Owned(rel_str.replace('\\', "/"));
        #[cfg(not(windows))]
        let rel_normalized: std::borrow::Cow<'_, str> = std::borrow::Cow::Borrowed(rel_str);
        if (skip_links && has_git_component(rel_path)) || !allow_path(rel_normalized.as_ref()) {
            continue;
        }
        scanned += 1;
        if scanned > MAX_FILES || bytes_read >= MAX_TOTAL_BYTES {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            return Ok(TextSearchResult { files, truncated: true });
        }
        #[cfg(unix)]
        let Some(bytes) = read_inside_unix(&pinned_root, rel_path, skip_links) else {
            continue;
        };
        #[cfg(not(unix))]
        let Some(bytes) = read_inside(&root, entry.path(), skip_links) else { continue };
        bytes_read += bytes.len() as u64;
        // Binary and non-UTF-8 files are skipped, as in VS Code's default search.
        if bytes[..bytes.len().min(8192)].contains(&0) {
            continue;
        }
        let Ok(content) = String::from_utf8(bytes) else { continue };
        let mut matches = Vec::new();
        for (index, line) in content.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let spans: Vec<_> = matcher
                .find_iter(line)
                .filter(|m| m.start() < m.end())
                .take(MAX_MATCHES - total)
                .map(|m| (m.start(), m.end()))
                .collect();
            if spans.is_empty() {
                continue;
            }
            total += spans.len();
            matches.push(preview(line, index + 1, &spans));
            if total >= MAX_MATCHES {
                break;
            }
        }
        if !matches.is_empty() {
            files.push(TextFileMatches {
                path: rel_normalized.into_owned(),
                matches,
                root: None,
                root_alias: None,
            });
        }
        if total >= MAX_MATCHES {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            return Ok(TextSearchResult { files, truncated: true });
        }
    }
    // The walk is unsorted (sorting would buffer whole directories); order the bounded result.
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(TextSearchResult { files, truncated: false })
}

fn has_git_component(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(".git"))
    })
}

/// Reads a regular file through one opened handle, refusing it if any path component is a
/// symlink or resolves outside `root`; `skip_links` also refuses `.git` components and files
/// with more than one hard link (checked on the opened handle).
#[cfg_attr(all(unix, not(test)), allow(dead_code))]
fn read_inside(root: &Path, path: &Path, skip_links: bool) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        let pinned_root =
            crate::checkout::with_any_mount(|| crate::checkout::open_checkout_dir(root)).ok()?;
        let relative = path.strip_prefix(root).ok()?;
        read_inside_unix(&pinned_root, relative, skip_links)
    }
    #[cfg(windows)]
    {
        let file = open_inside_windows(root, path, skip_links)?;
        read_inside_file(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let relative = path.strip_prefix(root).ok()?;
        if skip_links
            || has_git_component(relative)
            || !path.canonicalize().ok()?.starts_with(root)
            || std::fs::symlink_metadata(path)
                .ok()?
                .file_type()
                .is_symlink()
        {
            return None;
        }
        read_inside_file(std::fs::File::open(path).ok()?)
    }
}

fn read_inside_file(file: std::fs::File) -> Option<Vec<u8>> {
    use std::io::Read;
    let opened = file.metadata().ok()?;
    if !opened.is_file() || opened.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_FILE_BYTES).then_some(bytes)
}

#[cfg(unix)]
fn read_inside_unix(
    pinned_root: &crate::checkout::CheckoutDir,
    relative: &Path,
    skip_links: bool,
) -> Option<Vec<u8>> {
    let file = open_inside_unix(pinned_root, relative, skip_links)?;
    read_inside_file(file)
}

/// Traverses `relative` component by component from `pinned_root` using `openat(..., O_NOFOLLOW)`,
/// never calling `canonicalize()` or pathname `symlink_metadata()`.
#[cfg(unix)]
fn open_inside_unix(
    pinned_root: &crate::checkout::CheckoutDir,
    relative: &Path,
    skip_links: bool,
) -> Option<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

    if skip_links && has_git_component(relative) {
        return None;
    }
    let mut components = relative.components();
    let std::path::Component::Normal(leaf) = components.next_back()? else {
        return None;
    };
    let mut parent: Option<OwnedFd> = None;
    for part in components {
        let std::path::Component::Normal(part) = part else {
            return None;
        };
        let c_name = CString::new(part.as_bytes()).ok()?;
        let dir_fd = parent
            .as_ref()
            .map_or(pinned_root.child_cwd_fd().as_raw_fd(), |fd| fd.as_raw_fd());
        // Search confines like Design (no-follow opens from the pinned root) on any mount.
        let next = crate::tool_images::open_directory_at(
            dir_fd,
            &c_name,
            crate::tool_images::MountPolicy::Any,
        )
        .ok()?;
        parent = Some(next);
    }
    let c_leaf = CString::new(leaf.as_bytes()).ok()?;
    let dir_fd = parent
        .as_ref()
        .map_or(pinned_root.child_cwd_fd().as_raw_fd(), |fd| fd.as_raw_fd());
    let raw = unsafe {
        libc::openat(
            dir_fd,
            c_leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return None;
    }
    let file = unsafe { std::fs::File::from_raw_fd(raw) };
    let opened = file.metadata().ok()?;
    if !opened.is_file() || (skip_links && opened.nlink() > 1) {
        return None;
    }
    Some(file)
}

#[cfg(any(windows, test))]
fn grep_file_allowed(reparse: bool, directory: bool, links: u32, skip_links: bool) -> bool {
    !reparse && !directory && (!skip_links || links <= 1)
}

#[cfg(windows)]
fn open_inside_windows(root: &Path, path: &Path, skip_links: bool) -> Option<std::fs::File> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        },
    };

    let relative = path.strip_prefix(root).ok()?;
    if skip_links && has_git_component(relative) {
        return None;
    }
    let mut components = relative.components();
    let std::path::Component::Normal(name) = components.next_back()? else {
        return None;
    };
    let mut parent =
        crate::checkout::with_any_mount(|| crate::checkout::open_checkout_dir(root)).ok()?;
    let canonical_root = parent.canonical_path().to_path_buf();
    for part in components {
        let std::path::Component::Normal(part) = part else {
            return None;
        };
        parent = parent.open_child(part).ok()?;
    }
    let candidate = parent.canonical_path().join(name);
    let open = || {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&candidate)
            .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        if !grep_file_allowed(
            info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
            info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
            info.nNumberOfLinks,
            skip_links,
        ) {
            return None;
        }
        let resolved = crate::checkout::CheckoutDir::windows_final_path(&file).ok()?;
        if !resolved.starts_with(&canonical_root)
            || resolved.parent() != Some(parent.canonical_path())
        {
            return None;
        }
        let identity = (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        );
        Some((file, identity))
    };
    let (file, identity) = open()?;
    let (_live, live_identity) = open()?;
    (identity == live_identity).then_some(file)
}

/// A trimmed window of the line around its first match; ranges are UTF-16 offsets into it.
fn preview(line: &str, number: usize, spans: &[(usize, usize)]) -> TextMatch {
    // A match may begin inside the leading whitespace (`\s+`); never trim past it.
    let mut start = (line.len() - line.trim_start().len()).min(spans[0].0);
    if line[start..spans[0].0].chars().count() > CONTEXT_BEFORE * 2 {
        start = spans[0].0;
        for _ in 0..CONTEXT_BEFORE {
            start -= line[..start].chars().next_back().map_or(0, char::len_utf8);
        }
    }
    let end = line[start..].char_indices().nth(PREVIEW_CHARS).map_or(line.len(), |(i, _)| start + i);
    let utf16 = |to: usize| line[start..to].encode_utf16().count();
    let ranges = spans
        .iter()
        .filter(|(s, _)| *s >= start && *s < end)
        .map(|&(s, e)| [utf16(s), utf16(e.min(end))])
        .collect();
    TextMatch { line: number, text: line[start..end].to_owned(), ranges }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("pandacode-text-search-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            Self(root.canonicalize().unwrap())
        }
        fn write(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        fn search(&self, query: &str, case: bool, word: bool, regex: bool) -> TextSearchResult {
            search_text(&self.0, query, case, word, regex).unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn hits(result: &TextSearchResult) -> Vec<(String, usize)> {
        result.files.iter().flat_map(|f| f.matches.iter().map(|m| (f.path.clone(), m.line))).collect()
    }

    #[test]
    fn finds_lines_with_trimmed_previews_and_utf16_ranges() {
        let f = Fixture::new();
        f.write("src/app.ts", "const a = 1;\r\n    // héllo useState here\nuseState(useState)\n");
        let result = f.search("usestate", false, false, false);
        assert!(!result.truncated);
        assert_eq!(hits(&result), [("src/app.ts".to_owned(), 2), ("src/app.ts".to_owned(), 3)]);
        let first = &result.files[0].matches[0];
        assert_eq!(first.text, "// héllo useState here");
        assert_eq!(first.ranges, [[9, 17]]);
        assert_eq!(result.files[0].matches[1].ranges, [[0, 8], [9, 17]]);
    }

    #[test]
    fn match_case_whole_word_and_regex_toggles() {
        let f = Fixture::new();
        f.write("a.txt", "Token\ntoken\ntokens\n");
        assert_eq!(hits(&f.search("token", false, false, false)).len(), 3);
        assert_eq!(hits(&f.search("token", true, false, false)).iter().map(|h| h.1).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(hits(&f.search("token", false, true, false)).iter().map(|h| h.1).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(hits(&f.search("tok.ns?$", false, false, true)).len(), 3);
        // Without regex mode the pattern is literal.
        assert!(hits(&f.search("tok.ns", false, false, false)).is_empty());
    }

    #[test]
    fn skips_ignored_excluded_binary_and_large_files() {
        let f = Fixture::new();
        f.write(".gitignore", "secret.txt\n");
        f.write("secret.txt", "needle");
        f.write("node_modules/pkg/index.js", "needle");
        f.write(".git/config", "needle");
        f.write("image.bin", b"needle\0\x01");
        f.write("big.txt", format!("needle{}", "x".repeat(MAX_FILE_BYTES as usize)));
        f.write(".env.example", "needle");
        f.write("keep.md", "needle");
        let found: Vec<_> = f.search("needle", false, false, false).files.into_iter().map(|f| f.path).collect();
        assert_eq!(found, [".env.example", "keep.md"]);
    }

    #[test]
    fn stops_at_the_match_limit() {
        let f = Fixture::new();
        f.write("many.txt", "x\n".repeat(MAX_MATCHES + 10));
        let result = f.search("x", false, false, false);
        assert!(result.truncated);
        assert_eq!(result.files[0].matches.len(), MAX_MATCHES);
    }

    #[test]
    fn long_lines_keep_context_before_the_match() {
        let f = Fixture::new();
        f.write("long.txt", format!("{}needle{}", "é".repeat(500), "z".repeat(500)));
        let m = &f.search("needle", false, false, false).files[0].matches[0];
        assert_eq!(m.ranges, [[CONTEXT_BEFORE, CONTEXT_BEFORE + 6]]);
        assert_eq!(m.text.chars().count(), PREVIEW_CHARS);
    }

    #[test]
    fn matches_inside_leading_whitespace_without_panicking() {
        let f = Fixture::new();
        f.write("indent.txt", "    foo\n   \n");
        let result = f.search(r"\s+", false, false, true);
        let lines: Vec<_> = result.files[0].matches.iter().map(|m| (m.line, m.text.as_str(), m.ranges.clone())).collect();
        assert_eq!(lines, [(1, "    foo", vec![[0, 4]]), (2, "   ", vec![[0, 3]])]);
        assert_eq!(f.search("  ", false, false, false).files[0].matches[0].ranges, [[0, 2], [2, 4]]);
    }

    #[test]
    fn whole_word_only_bounds_literal_edges_that_are_word_characters() {
        let f = Fixture::new();
        f.write("calls.ts", "call foo()\nfoo(); x@foo y\n");
        let lines = |query| hits(&f.search(query, false, true, false)).iter().map(|h| h.1).collect::<Vec<_>>();
        assert_eq!(lines("foo()"), [1, 2]);
        assert_eq!(lines("@foo"), [2]);
        assert!(lines("fo").is_empty());
    }

    #[test]
    fn one_long_line_cannot_exceed_the_match_limit() {
        let f = Fixture::new();
        f.write("minified.js", "a".repeat(MAX_MATCHES * 3));
        let result = f.search("a", false, false, false);
        assert!(result.truncated);
        assert_eq!(result.files[0].matches.len(), 1);
        assert_eq!(result.files[0].matches[0].ranges.len(), PREVIEW_CHARS);
    }

    #[test]
    fn rejects_invalid_queries() {
        let f = Fixture::new();
        assert!(search_text(&f.0, "", false, false, false).is_err());
        assert!(search_text(&f.0, "a\0b", false, false, false).is_err());
        let error = search_text(&f.0, "(unclosed", false, false, true).unwrap_err();
        assert!(error.starts_with("Invalid regular expression"), "{error}");
        // The same text is fine as a literal.
        assert!(search_text(&f.0, "(unclosed", false, false, false).is_ok());
    }

    #[test]
    fn grep_metadata_refuses_reparse_points_directories_and_phone_hard_links() {
        assert!(grep_file_allowed(false, false, 1, true));
        assert!(grep_file_allowed(false, false, 2, false));
        assert!(!grep_file_allowed(false, false, 2, true));
        assert!(!grep_file_allowed(true, false, 1, false));
        assert!(!grep_file_allowed(false, true, 1, false));
    }

    #[test]
    fn read_inside_refuses_symlinks_and_outside_paths() {
        let f = Fixture::new();
        f.write("ok.txt", "hi");
        assert_eq!(read_inside(&f.0, &f.0.join("ok.txt"), false).unwrap(), b"hi");
        let other = Fixture::new();
        other.write("x.txt", "hi");
        assert!(read_inside(&f.0, &other.0.join("x.txt"), false).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.0.join("x.txt"), f.0.join("link.txt")).unwrap();
            assert!(read_inside(&f.0, &f.0.join("link.txt"), true).is_none());
        }
    }

    #[test]
    fn results_are_ordered_by_path_without_a_sorted_walk() {
        let f = Fixture::new();
        for name in ["c.txt", "a/z.txt", "b.txt", "a/a.txt"] {
            f.write(name, "needle");
        }
        let paths: Vec<_> = f.search("needle", false, false, false).files.into_iter().map(|f| f.path).collect();
        assert_eq!(paths, ["a/a.txt", "a/z.txt", "b.txt", "c.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks_out_of_the_project() {
        let outside = Fixture::new();
        outside.write("outside.txt", "needle");
        let f = Fixture::new();
        std::os::unix::fs::symlink(&outside.0, f.0.join("link")).unwrap();
        assert!(f.search("needle", false, false, false).files.is_empty());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn phone_searches_skip_hard_linked_files() {
        let outside = Fixture::new();
        outside.write("id_rsa", "needle secret");
        let f = Fixture::new();
        f.write("plain.txt", "needle");
        std::fs::hard_link(outside.0.join("id_rsa"), f.0.join("notes.txt")).unwrap();
        let paths = |result: TextSearchResult| result.files.into_iter().map(|file| file.path).collect::<Vec<_>>();
        assert_eq!(
            paths(search_text_for_phone(&f.0, "needle", false, false, false, |_| true).unwrap()),
            ["plain.txt"],
            "the hard link is never read for a phone"
        );
        assert_eq!(paths(f.search("needle", false, false, false)), ["notes.txt", "plain.txt"], "the desktop's search is unchanged");
        assert!(read_inside(&f.0, &f.0.join("notes.txt"), true).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn read_inside_refuses_symlink_intermediate_directories() {
        let outside = Fixture::new();
        outside.write("secret.txt", "needle outside");
        let f = Fixture::new();
        f.write("real/nested.txt", "needle inside");
        std::os::unix::fs::symlink(&outside.0, f.0.join("out_link")).unwrap();
        std::os::unix::fs::symlink(f.0.join("real"), f.0.join("in_link")).unwrap();
        assert_eq!(
            read_inside(&f.0, &f.0.join("real/nested.txt"), true).unwrap(),
            b"needle inside"
        );
        assert!(
            read_inside(&f.0, &f.0.join("out_link/secret.txt"), false).is_none(),
            "intermediate symlink to outside directory is refused"
        );
        assert!(
            read_inside(&f.0, &f.0.join("out_link/secret.txt"), true).is_none(),
            "intermediate symlink to outside directory is refused for phone"
        );
        assert!(
            read_inside(&f.0, &f.0.join("in_link/nested.txt"), true).is_none(),
            "intermediate symlink even inside the project is refused"
        );
    }

    #[test]
    fn phone_search_pre_read_filter_rejects_secrets_and_git_before_reading() {
        let f = Fixture::new();
        f.write(".env", "needle secret");
        f.write(".git/config", "needle git");
        f.write("nested/.git/HEAD", "needle nested git");
        f.write("plain.txt", "needle ok");
        let seen = std::cell::RefCell::new(Vec::<String>::new());
        let result = search_text_for_phone(&f.0, "needle", false, false, false, |rel| {
            seen.borrow_mut().push(rel.to_owned());
            rel != ".env"
        })
        .unwrap();
        let paths: Vec<_> = result.files.into_iter().map(|file| file.path).collect();
        assert_eq!(paths, ["plain.txt"]);
        assert!(
            seen.borrow().iter().any(|p| p == ".env"),
            "filter saw .env before reading"
        );
        assert!(
            seen.borrow().iter().all(|p| !p.contains(".git")),
            ".git entries are excluded before filter/read"
        );
        assert!(
            read_inside(&f.0, &f.0.join(".git/config"), true).is_none(),
            "direct read_inside refuses .git paths when skip_links is true"
        );
        assert!(
            read_inside(&f.0, &f.0.join("nested/.git/HEAD"), true).is_none(),
            "direct read_inside refuses nested .git paths when skip_links is true"
        );
    }
}
