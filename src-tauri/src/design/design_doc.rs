//! Safe, revision-checked storage and structural validation for `<root>/DESIGN.md`.
use crate::checkout::{
    filename_component, in_checkout, recheck_live_checkout, require_local_mount_in,
    with_local_only, CheckoutDir, FileKey, HARD_LINKED, NOT_REGULAR,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use super::artboards::live_artboard_names;
use super::file_io::{checked_read_metadata, oversized_read, read_file_bytes, read_stable_bytes};
use super::fs::{file_fingerprint, js_revision, open_design_dir_read, DesignStat};
use super::read_lock::with_design_read_lock;
use super::system::DesignSystemPayload;
use super::{has_disallowed_invisible, strip_disallowed_invisible, Result, MAX_ARTBOARD};
#[cfg(any(unix, windows))]
use super::file_io::bump_modified;
#[cfg(not(unix))]
use super::file_io::hard_linked_file;
#[cfg(not(unix))]
use crate::checkout::open_no_follow;
#[cfg(unix)]
use super::fs::{rename_noreplace, sync_directory, DesignDir};
#[cfg(unix)]
use std::time::UNIX_EPOCH;
#[cfg(windows)]
use crate::checkout::{rename_by_handle, set_file_information};

pub const DESIGN_DOC_FILE: &str = "DESIGN.md";

pub(crate) fn is_design_doc_path(mut path: &str) -> bool {
    while path.starts_with("./") || (cfg!(windows) && path.starts_with(".\\")) {
        path = &path[2..];
    }
    path.eq_ignore_ascii_case(DESIGN_DOC_FILE)
}
#[cfg(unix)]
pub(super) const DESIGN_DOC_STAGE_PREFIX: &str = ".pandacode-design-doc-stage-";
#[cfg(windows)]
pub(super) const DESIGN_DOC_TMP_PREFIX: &str = ".pandacode-design-doc-tmp-";
pub const MAX_DESIGN_DOC: u64 = 256 * 1024;
pub(super) const MAX_DESIGN_DOC_SNAPSHOT: u64 = MAX_DESIGN_DOC * 2;

pub(super) const DESIGN_DOC_HIDDEN: &str =
    "DESIGN.md cannot contain hidden or control characters.";
pub(super) const DESIGN_DOC_STRIPPED: &str =
    "Removed hidden or control characters from DESIGN.md.";
const DESIGN_DOC_TOO_LARGE_OR_NUL: &str = "DESIGN.md is too large or contains NUL.";
const DESIGN_DOC_NON_UTF8: &str = "DESIGN.md must be UTF-8 text.";
#[cfg(unix)]
const DESIGN_DOC_UNREADABLE: &str = "DESIGN.md could not be read.";
pub(super) const DESIGN_DOC_CONFLICT: &str =
    "DESIGN.md conflict: it changed since this edit began. Reload before saving.";
pub(super) const DESIGN_DOC_PUBLICATION_CONFLICT: &str =
    "DESIGN.md conflict: it changed during publication. Reload before saving.";
pub(super) const DESIGN_DOC_UNVERIFIED_CONFLICT: &str =
    "DESIGN.md conflict: existing DESIGN.md could not be verified because it is unreadable or oversized. Inspect and repair it before saving.";

const MIN_DESIGN_DOC_BYTES: usize = 400;
const MIN_DESIGN_DOC_HEADINGS: usize = 3;

const MISSING_SUBSTANTIVE: &str = "substantive design specification (at least 400 bytes)";
const MISSING_HEADINGS: &str = "structured sections (at least 3 Markdown headings)";
const MISSING_PHILOSOPHY: &str = "design philosophy or aesthetic direction";
const MISSING_FOUNDATIONS: &str = "visual foundations (colors, typography, spacing, or tokens)";
const MISSING_COMPONENTS: &str = "components, layout, interaction, or accessibility guidance";

const PHILOSOPHY_STEMS: [&str; 8] = [
    "philosophy",
    "principle",
    "aesthetic",
    "direction",
    "voice",
    "tone",
    "ethos",
    "rationale",
];
const FOUNDATIONS_STEMS: [&str; 10] = [
    "color",
    "palette",
    "typography",
    "type scale",
    "font",
    "spacing",
    "surface",
    "elevation",
    "token",
    "theme",
];
const COMPONENTS_STEMS: [&str; 10] = [
    "component",
    "layout",
    "grid",
    "interaction",
    "motion",
    "state",
    "accessibility",
    "contrast",
    "responsive",
    "pattern",
];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesignDocSnapshot {
    pub exists: bool,
    pub content: String,
    pub modified: u64,
    pub unverified: bool,
    pub warning: Option<String>,
    pub valid: bool,
    pub missing: Vec<&'static str>,
}

impl DesignDocSnapshot {
    fn absent() -> Self {
        Self {
            exists: false,
            content: String::new(),
            modified: 0,
            unverified: false,
            warning: None,
            valid: false,
            missing: Vec::new(),
        }
    }

    fn unverified(warning: String) -> Self {
        Self {
            exists: true,
            content: String::new(),
            modified: 0,
            unverified: true,
            warning: Some(warning),
            valid: false,
            missing: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesignDocValidation {
    pub valid: bool,
    pub missing: Vec<&'static str>,
    pub heading_count: usize,
    pub bytes: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesignWorkspaceSummary {
    pub has_design_doc: bool,
    pub design_doc_valid: bool,
    pub design_doc_modified: u64,
    pub design_doc_mtime_ms: Option<i64>,
    pub design_doc_write_at: Option<i64>,
    pub design_doc_content_hash: Option<String>,
    pub design_doc_missing: Vec<&'static str>,
    pub has_tokens: bool,
    pub artboard_count: usize,
    pub artboard_hashes: Vec<(String, String)>,
    pub checkout_token: Option<String>,
}

const MAX_DESIGN_DOC_WRITES: usize = 256;

#[derive(PartialEq, Eq)]
struct DesignDocWriteKey {
    checkout_token: String,
    content_hash: String,
    modified: u64,
}

/// Bounded write-time timestamps for `DESIGN.md` commits made via `pandacode_design_system`,
/// keyed by `(checkout_token, content_hash, modified)` so coarse filesystem `bump_modified`
/// offsets (+1–2s into the future) never make a real write appear newer than later code edits.
static DESIGN_DOC_WRITES: Mutex<VecDeque<(DesignDocWriteKey, i64)>> = Mutex::new(VecDeque::new());

pub(crate) fn record_design_doc_write(
    checkout_token: &str,
    content: &str,
    modified: u64,
    written_at: i64,
) {
    let key = DesignDocWriteKey {
        checkout_token: checkout_token.to_owned(),
        content_hash: format!("{:x}", Sha256::digest(content.as_bytes())),
        modified,
    };
    let mut writes = DESIGN_DOC_WRITES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    writes.retain(|(existing, _)| existing != &key);
    writes.push_back((key, written_at));
    while writes.len() > MAX_DESIGN_DOC_WRITES {
        writes.pop_front();
    }
}

pub(crate) fn recorded_design_doc_write_at(
    checkout_token: &str,
    content_hash: &str,
    modified: u64,
) -> Option<i64> {
    let writes = DESIGN_DOC_WRITES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    writes
        .iter()
        .rev()
        .find(|(key, _)| {
            key.checkout_token == checkout_token
                && key.content_hash == content_hash
                && key.modified == modified
        })
        .map(|(_, at)| *at)
}

fn parse_fence_open(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 || indent >= bytes.len() {
        return None;
    }
    let ch = bytes[indent];
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = bytes[indent..].iter().take_while(|&&b| b == ch).count();
    if len < 3 {
        return None;
    }
    let info = &bytes[indent + len..];
    // CommonMark §4.5: backtick fence info strings cannot contain backticks.
    if ch == b'`' && info.contains(&b'`') {
        return None;
    }
    Some((ch, len))
}

fn is_fence_close(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 || indent >= bytes.len() {
        return false;
    }
    let count = bytes[indent..]
        .iter()
        .take_while(|&&b| b == fence_char)
        .count();
    count >= fence_len
        && bytes[indent + count..]
            .iter()
            .all(|&b| b == b' ' || b == b'\t')
}

fn markdown_line(input: &str) -> (&str, &str) {
    let Some(end) = input.find(['\r', '\n']) else {
        return (input, "");
    };
    let ending_len = if input[end..].starts_with("\r\n") { 2 } else { 1 };
    input.split_at(end + ending_len)
}

fn raw_html_close_tag(line: &str) -> Option<&'static str> {
    let tag = line.strip_prefix('<')?;
    for (name, close) in [
        ("pre", "</pre>"), ("script", "</script>"),
        ("style", "</style>"), ("textarea", "</textarea>"),
    ] {
        if tag.get(..name.len()).is_some_and(|start| start.eq_ignore_ascii_case(name))
            && matches!(tag.as_bytes().get(name.len()), None | Some(b' ' | b'\t' | b'>'))
        {
            return Some(close);
        }
    }
    None
}

fn is_indented(line: &str) -> bool {
    let indent = line.bytes().take_while(|&b| matches!(b, b' ' | b'\t'));
    indent.take(4).enumerate().any(|(i, b)| i == 3 || b == b'\t')
}

fn starts_markdown_block(line: &str) -> bool {
    let line = line.trim_end_matches(['\r', '\n']);
    let unindented = line.trim_start_matches(' ');
    if line.trim_matches([' ', '\t']).is_empty() {
        return true;
    }
    if is_indented(line) {
        return false; // Indented code cannot interrupt a paragraph.
    }
    let thematic_break = b"-*_".iter().copied().any(|marker| {
        let mut marks = line.bytes().filter(|b| !matches!(b, b' ' | b'\t'));
        marks.next() == Some(marker) && marks.next() == Some(marker)
            && marks.next() == Some(marker) && marks.all(|b| b == marker)
    });
    thematic_break || unindented.starts_with("<!--") || unindented.starts_with('>')
        || atx_heading_body(line).is_some() || parse_fence_open(line).is_some()
        || raw_html_close_tag(unindented).is_some()
}

fn through_closing_line(mut input: &str, is_close: impl Fn(&str) -> bool) -> &str {
    while !input.is_empty() {
        let (raw, rest) = markdown_line(input);
        input = rest;
        if is_close(raw.trim_end_matches(['\r', '\n'])) {
            break;
        }
    }
    input
}

fn backtick_run(text: &str) -> usize {
    text.bytes().take_while(|&b| b == b'`').count()
}

fn code_span_len(text: &str) -> usize {
    let opening = backtick_run(text);
    let mut offset = opening;
    while let Some(next) = text[offset..].find('`') {
        offset += next;
        let closing = backtick_run(&text[offset..]);
        offset += closing;
        if closing == opening {
            return offset;
        }
    }
    opening
}

fn append_without_comments(mut input: &str, visible: &mut String, in_comment: &mut bool) {
    while !input.is_empty() {
        if *in_comment {
            let Some((_, rest)) = input.split_once("-->") else { return };
            *in_comment = false;
            input = rest;
            continue;
        }
        let Some(start) = input.find(['<', '`', '\\']) else {
            visible.push_str(input);
            return;
        };
        visible.push_str(&input[..start]);
        input = &input[start..];
        if let Some(rest) = input.strip_prefix("<!--") {
            *in_comment = true;
            input = rest;
            continue;
        }
        let len = match input.as_bytes() {
            [b'`', ..] => code_span_len(input),
            [b'\\', next, ..] if next.is_ascii_punctuation() => 2,
            _ => 1,
        };
        visible.push_str(&input[..len]);
        input = &input[len..];
    }
}

fn validation_text(content: &str) -> (usize, usize, String) {
    let mut visible = String::new();
    let mut prose = String::new();
    let mut headings = 0;
    let mut in_comment = false;
    let mut input = content;
    while !input.is_empty() {
        let (raw, mut rest) = markdown_line(input);
        let line = raw.trim_end_matches(['\r', '\n']);
        let mut excluded_from_prose = false;
        if !in_comment {
            if let Some((marker, len)) = parse_fence_open(line) {
                rest = through_closing_line(rest, |line| is_fence_close(line, marker, len));
                excluded_from_prose = true;
            } else if is_indented(line) {
                while !rest.is_empty() {
                    let (raw, next) = markdown_line(rest);
                    if !is_indented(raw) && !raw.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
                        break;
                    }
                    rest = next;
                }
                excluded_from_prose = true;
            } else if let Some(close) = raw_html_close_tag(line.trim_start_matches(' ')) {
                rest = through_closing_line(input, |line| {
                    line.as_bytes().windows(close.len()).any(|part| part.eq_ignore_ascii_case(close.as_bytes()))
                });
                excluded_from_prose = true;
            } else if !starts_markdown_block(line) {
                // Code spans can extend across soft line breaks within the same paragraph.
                while !rest.is_empty() {
                    let (raw, next) = markdown_line(rest);
                    if starts_markdown_block(raw) {
                        break;
                    }
                    rest = next;
                }
            }
        }

        let block = &input[..input.len() - rest.len()];
        if excluded_from_prose {
            visible.push_str(block);
            prose.push('\n');
        } else {
            let heading = !in_comment && is_markdown_heading(line);
            let start = visible.len();
            append_without_comments(block, &mut visible, &mut in_comment);
            let text = &visible[start..];
            headings += usize::from(heading && is_markdown_heading(text));
            prose.push_str(text);
            // Keep stems on either side of a multiline comment from running together.
            if !text.ends_with(['\r', '\n']) {
                prose.push('\n');
            }
        }
        input = rest;
    }
    (visible.trim().len(), headings, prose)
}

fn atx_heading_body(line: &str) -> Option<&str> {
    let unindented = line.trim_start_matches(' ');
    if line.len() - unindented.len() > 3 {
        return None;
    }
    let hashes = unindented.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &unindented[hashes..];
    matches!(rest.as_bytes().first(), None | Some(b' ' | b'\t')).then_some(rest)
}

fn is_markdown_heading(line: &str) -> bool {
    let line = line.trim_end_matches(['\r', '\n']);
    atx_heading_body(line).is_some_and(|body| !body.trim().trim_end_matches('#').is_empty())
}

fn contains_stem(haystack: &str, stem: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut offset = 0;
    while let Some(pos) = haystack[offset..].find(stem) {
        let idx = offset + pos;
        if idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric() {
            return true;
        }
        offset = idx + 1;
    }
    false
}

fn covers_pillar(haystack: &str, stems: &[&str]) -> bool {
    stems.iter().any(|stem| contains_stem(haystack, stem))
}

pub(crate) fn validate_design_doc(content: &str) -> DesignDocValidation {
    let (bytes, heading_count, prose) = validation_text(content);
    let lower = prose.to_ascii_lowercase();

    let mut missing = Vec::new();
    if bytes < MIN_DESIGN_DOC_BYTES {
        missing.push(MISSING_SUBSTANTIVE);
    }
    if heading_count < MIN_DESIGN_DOC_HEADINGS {
        missing.push(MISSING_HEADINGS);
    }
    if !covers_pillar(&lower, &PHILOSOPHY_STEMS) {
        missing.push(MISSING_PHILOSOPHY);
    }
    if !covers_pillar(&lower, &FOUNDATIONS_STEMS) {
        missing.push(MISSING_FOUNDATIONS);
    }
    if !covers_pillar(&lower, &COMPONENTS_STEMS) {
        missing.push(MISSING_COMPONENTS);
    }

    DesignDocValidation {
        valid: missing.is_empty(),
        missing,
        heading_count,
        bytes,
    }
}

pub(super) fn blind_design_doc_write_error(current: u64) -> String {
    format!(
        "DESIGN.md already exists. Read it first (pandacode_design_system read), then pass \
         expected_design_doc_modified: {current} (its current revision; `designDocModified` from \
         the system read or pandacode_design_list) to change it."
    )
}

pub(super) fn check_design_doc_content(content: &str) -> Result<()> {
    if content.len() as u64 > MAX_DESIGN_DOC || content.contains('\0') {
        return Err(DESIGN_DOC_TOO_LARGE_OR_NUL.into());
    }
    if has_disallowed_invisible(content, true) {
        return Err(DESIGN_DOC_HIDDEN.into());
    }
    Ok(())
}

fn check_design_doc_revision(
    current: &DesignDocSnapshot,
    expected_modified: Option<u64>,
    require_expected_on_overwrite: bool,
    repair_unverified: bool,
) -> Result<()> {
    if repair_unverified {
        if !current.unverified || expected_modified.is_some_and(|expected| expected != 0) {
            return Err(DESIGN_DOC_CONFLICT.into());
        }
        return Ok(());
    }
    if current.unverified {
        return Err(DESIGN_DOC_UNVERIFIED_CONFLICT.into());
    }
    if !current.exists {
        if expected_modified.is_some_and(|expected| expected != 0) {
            return Err(DESIGN_DOC_CONFLICT.into());
        }
        return Ok(());
    }
    match expected_modified {
        Some(expected) if expected != current.modified => Err(DESIGN_DOC_CONFLICT.into()),
        Some(_) => Ok(()),
        None if require_expected_on_overwrite => Err(blind_design_doc_write_error(current.modified)),
        None => Ok(()),
    }
}

pub(super) struct DesignDocBaseline {
    checkout_token: String,
    target: Option<DesignStat>,
}

pub(super) fn check_design_doc_save_unlocked(
    root: &Path,
    content: &str,
    expected_modified: Option<u64>,
    require_expected_on_overwrite: bool,
    repair_unverified: bool,
) -> Result<DesignDocBaseline> {
    check_design_doc_content(content)?;
    with_local_only(|| {
        in_checkout(root, |checkout| {
            require_local_mount_in(checkout)?;
            // Capture a no-follow identity before opening, even if the read will be denied.
            let before = stat_root_entry(checkout, DESIGN_DOC_FILE)?;
            let (current, target) = read_design_doc_with_stat_in(checkout)?;
            if !same_publication_target(before.as_ref(), target.as_ref()) {
                return Err(DESIGN_DOC_PUBLICATION_CONFLICT.into());
            }
            check_design_doc_revision(
                &current,
                expected_modified,
                require_expected_on_overwrite,
                repair_unverified,
            )?;
            Ok(DesignDocBaseline {
                checkout_token: checkout.token(),
                target,
            })
        })
    })
}

#[allow(dead_code)]
pub(crate) fn read_design_doc(root: &Path) -> Result<DesignDocSnapshot> {
    with_local_only(|| with_design_read_lock(root, || read_design_doc_unlocked(root)))
}

pub(crate) fn read_design_doc_unlocked(root: &Path) -> Result<DesignDocSnapshot> {
    with_local_only(|| in_checkout(root, read_design_doc_in))
}

pub(super) fn read_design_doc_in(checkout: &CheckoutDir) -> Result<DesignDocSnapshot> {
    with_local_only(|| {
        require_local_mount_in(checkout)?;
        read_design_doc_with_stat_in(checkout).map(|(snapshot, _)| snapshot)
    })
}

fn read_design_doc_with_stat_in(
    checkout: &CheckoutDir,
) -> Result<(DesignDocSnapshot, Option<DesignStat>)> {
    with_local_only(|| {
        require_local_mount_in(checkout)?;
        read_design_doc_with_stat_local_in(checkout)
    })
}

fn read_design_doc_with_stat_local_in(
    checkout: &CheckoutDir,
) -> Result<(DesignDocSnapshot, Option<DesignStat>)> {
    let opened = open_root_entry(checkout, DESIGN_DOC_FILE)?;
    let file = match opened {
        Ok(Some(file)) => file,
        Ok(None) => return Ok((DesignDocSnapshot::absent(), None)),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            #[cfg(unix)]
            {
                // No readable handle exists in this case. Capture the no-follow
                // metadata baseline as part of the unverified snapshot itself.
                let stat = stat_root_entry(checkout, DESIGN_DOC_FILE)?
                    .ok_or(DESIGN_DOC_PUBLICATION_CONFLICT)?;
                return Ok((
                    DesignDocSnapshot::unverified(DESIGN_DOC_UNREADABLE.into()),
                    Some(stat),
                ));
            }
            #[cfg(not(unix))]
            {
                return Err(error.to_string());
            }
        }
        Err(error) => return Err(error.to_string()),
    };

    let metadata = checked_read_metadata(&file)?;
    // Match the baseline to the handle and metadata that the bounded read verifies.
    let stat = DesignStat {
        len: metadata.len(),
        modified: metadata.modified().map_err(|error| error.to_string())?,
        key: FileKey::of(&file, &metadata)?,
    };
    if metadata.len() > MAX_DESIGN_DOC_SNAPSHOT {
        return Ok((
            DesignDocSnapshot::unverified(oversized_read(DESIGN_DOC_FILE, MAX_DESIGN_DOC)),
            Some(stat),
        ));
    }

    let bytes = read_stable_bytes(&file, DESIGN_DOC_FILE, MAX_DESIGN_DOC_SNAPSHOT, &metadata)?;
    if bytes.len() as u64 > MAX_DESIGN_DOC {
        return Ok((
            DesignDocSnapshot::unverified(oversized_read(DESIGN_DOC_FILE, MAX_DESIGN_DOC)),
            Some(stat),
        ));
    }
    if bytes.contains(&0) {
        return Ok((
            DesignDocSnapshot::unverified(DESIGN_DOC_TOO_LARGE_OR_NUL.into()),
            Some(stat),
        ));
    }

    let modified = js_revision(file_fingerprint(&bytes, &metadata)?);
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok((
            DesignDocSnapshot::unverified(DESIGN_DOC_NON_UTF8.into()),
            Some(stat),
        ));
    };

    let (cleaned, stripped) = strip_disallowed_invisible(&text, true);
    let warning = stripped.then(|| DESIGN_DOC_STRIPPED.into());
    let validation = validate_design_doc(&cleaned);
    Ok((
        DesignDocSnapshot {
            exists: true,
            content: cleaned,
            modified,
            unverified: false,
            warning,
            valid: validation.valid,
            missing: validation.missing,
        },
        Some(stat),
    ))
}

#[cfg(test)]
pub(super) fn write_design_doc_unlocked(
    root: &Path,
    content: &str,
    expected_modified: Option<u64>,
    require_expected_on_overwrite: bool,
    repair_unverified: bool,
) -> Result<DesignDocSnapshot> {
    write_design_doc_unlocked_at(
        root,
        content,
        expected_modified,
        require_expected_on_overwrite,
        repair_unverified,
        std::time::SystemTime::now(),
    )
}

#[cfg(test)]
pub(super) fn write_design_doc_unlocked_at(
    root: &Path,
    content: &str,
    expected_modified: Option<u64>,
    require_expected_on_overwrite: bool,
    repair_unverified: bool,
    now: std::time::SystemTime,
) -> Result<DesignDocSnapshot> {
    with_local_only(|| {
        let baseline = check_design_doc_save_unlocked(
            root, content, expected_modified, require_expected_on_overwrite, repair_unverified,
        )?;
        in_checkout(root, |checkout| write_design_doc_in(checkout, content, baseline, now))
    })
}

pub(super) fn write_design_doc_with_baseline_unlocked(
    root: &Path,
    content: &str,
    baseline: DesignDocBaseline,
) -> Result<DesignDocSnapshot> {
    with_local_only(|| {
        in_checkout(root, |checkout| {
            write_design_doc_in(checkout, content, baseline, std::time::SystemTime::now())
        })
    })
}

fn check_publication_target(
    checkout: &CheckoutDir,
    previous: Option<&DesignStat>,
) -> Result<()> {
    let now = stat_root_entry(checkout, DESIGN_DOC_FILE).map_err(|error| {
        if matches!(error.as_str(), NOT_REGULAR | HARD_LINKED) {
            DESIGN_DOC_PUBLICATION_CONFLICT.to_owned()
        } else {
            error
        }
    })?;
    if !same_publication_target(previous, now.as_ref()) {
        return Err(DESIGN_DOC_PUBLICATION_CONFLICT.into());
    }
    Ok(())
}

fn same_publication_target(previous: Option<&DesignStat>, now: Option<&DesignStat>) -> bool {
    match (previous, now) {
        (None, None) => true,
        (Some(before), Some(after)) => {
            before.len == after.len
                && before.modified == after.modified
                && before.key == after.key
        }
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_DESIGN_DOC_VALIDATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn after_design_doc_validation(hook: impl FnOnce() + 'static) {
    AFTER_DESIGN_DOC_VALIDATION.with(|slot| assert!(slot.replace(Some(Box::new(hook))).is_none()));
}

fn write_design_doc_in(
    checkout: &CheckoutDir,
    content: &str,
    baseline: DesignDocBaseline,
    now: std::time::SystemTime,
) -> Result<DesignDocSnapshot> {
    with_local_only(|| {
        require_local_mount_in(checkout)?;
        write_design_doc_local_in(checkout, content, baseline, now)
    })
}

fn write_design_doc_local_in(
    checkout: &CheckoutDir,
    content: &str,
    baseline: DesignDocBaseline,
    now: std::time::SystemTime,
) -> Result<DesignDocSnapshot> {
    use std::io::Write;

    let DesignDocBaseline { checkout_token, target: previous } = baseline;
    #[cfg(test)]
    if let Some(hook) = AFTER_DESIGN_DOC_VALIDATION.with(|slot| slot.take()) {
        hook();
    }
    recheck_live_checkout(&checkout.canonical, &checkout_token)?;
    check_publication_target(checkout, previous.as_ref())?;
    let _ = checkout.sweep_design_doc_leftovers_at(now);
    let bytes = content.as_bytes();

    #[cfg(unix)]
    let modified = {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::MetadataExt;

        let target = filename_component(DESIGN_DOC_FILE)?;
        let stage_name = std::ffi::CString::new(format!(
            "{DESIGN_DOC_STAGE_PREFIX}{}",
            uuid::Uuid::new_v4().simple()
        ))
        .unwrap();
        let parent = checkout.fd.as_raw_fd();
        if unsafe { libc::mkdirat(parent, stage_name.as_ptr(), 0o700) } < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let result = (|| -> Result<u64> {
            let stage = fs::File::from(
                crate::tool_images::open_local_directory_at(parent, &stage_name)
                    .map_err(|e| e.to_string())?,
            );
            let metadata = stage.metadata().map_err(|e| e.to_string())?;
            if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o777 != 0o700 {
                return Err("Design staging directory is not private.".into());
            }
            let temp = c"file";
            let raw = unsafe {
                libc::openat(
                    stage.as_raw_fd(),
                    temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if raw < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let mut file = unsafe { fs::File::from_raw_fd(raw) };
            let published = (|| -> Result<u64> {
                file.write_all(bytes).map_err(|e| e.to_string())?;
                bump_modified(&file, previous.as_ref())?;
                file.sync_all().map_err(|e| e.to_string())?;
                DesignDir::verify_entry(&stage, temp, &file)?;
                recheck_live_checkout(&checkout.canonical, &checkout_token)?;
                // POSIX has no compare-and-swap rename for an existing entry. The pinned
                // checkout lock, pre-commit baseline, O_NOFOLLOW, verify_entry and this
                // last identity check narrow the external race to the rename itself.
                // FileKey includes ctime, so this also catches a changed mode on repair.
                // Creation uses atomic no-replace (RENAME_EXCL / RENAME_NOREPLACE).
                check_publication_target(checkout, previous.as_ref())?;
                if previous.is_none() {
                    rename_noreplace(stage.as_raw_fd(), temp, parent, &target).map_err(|error| {
                        if error.kind() == std::io::ErrorKind::AlreadyExists {
                            DESIGN_DOC_PUBLICATION_CONFLICT.to_owned()
                        } else {
                            error.to_string()
                        }
                    })?;
                } else if unsafe {
                    libc::renameat(
                        stage.as_raw_fd(),
                        temp.as_ptr(),
                        parent,
                        target.as_ptr(),
                    )
                } < 0
                {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                DesignDir::verify_entry(&checkout.fd, &target, &file)?;
                sync_directory(parent)?;
                let meta = file.metadata().map_err(|e| e.to_string())?;
                Ok(js_revision(file_fingerprint(bytes, &meta)?))
            })();
            if published.is_err() {
                unsafe { libc::unlinkat(stage.as_raw_fd(), temp.as_ptr(), 0) };
            }
            published
        })();
        let _ = unsafe { libc::unlinkat(parent, stage_name.as_ptr(), libc::AT_REMOVEDIR) };
        result?
    };

    #[cfg(windows)]
    let modified = {
        use std::os::windows::fs::OpenOptionsExt;
        const GENERIC_READ: u32 = 0x80000000;
        const GENERIC_WRITE: u32 = 0x40000000;
        const FILE_DISPOSITION_INFO: i32 = 4;
        const DELETE: u32 = 0x00010000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;

        let temp = checkout.pin.canonical.join(format!(
            "{DESIGN_DOC_TMP_PREFIX}{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        let mut published = false;
        let result = (|| -> Result<u64> {
            checkout.pin.verify(&file)?;
            if hard_linked_file(&file)? {
                return Err(HARD_LINKED.into());
            }
            file.write_all(bytes).map_err(|e| e.to_string())?;
            bump_modified(&file, previous.as_ref())?;
            let timestamp = file
                .metadata()
                .and_then(|meta| meta.modified())
                .map_err(|error| error.to_string())?;
            file.set_modified(timestamp)
                .map_err(|error| error.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            recheck_live_checkout(&checkout.canonical, &checkout_token)?;
            check_publication_target(checkout, previous.as_ref())?;
            rename_by_handle(&file, &checkout.pin, DESIGN_DOC_FILE, previous.is_some())
                .map_err(|error| {
                    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
                    // The shared handle helper returns the OS error as text.
                    let already_exists = [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]
                        .iter()
                        .any(|code| {
                            std::io::Error::from_raw_os_error(code.0 as i32).to_string() == error
                        });
                    if previous.is_none() && already_exists {
                        DESIGN_DOC_PUBLICATION_CONFLICT.to_owned()
                    } else {
                        error
                    }
                })?;
            published = true;
            file.sync_all().map_err(|error| error.to_string())?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            Ok(js_revision(file_fingerprint(bytes, &meta)?))
        })();
        match result {
            Ok(modified) => modified,
            Err(error) if published => return Err(error),
            Err(error) => {
                let _ = set_file_information(
                    &file,
                    FILE_DISPOSITION_INFO,
                    (&1u8 as *const u8).cast(),
                    1,
                );
                return Err(error);
            }
        }
    };

    #[cfg(not(any(unix, windows)))]
    let modified: u64 = {
        let _ = (bytes, previous);
        return Err("Atomic design writes are unsupported on this platform.".into());
    };

    record_design_doc_write(&checkout_token, content, modified, crate::storage::now());
    let validation = validate_design_doc(content);
    Ok(DesignDocSnapshot {
        exists: true,
        content: content.to_owned(),
        modified,
        unverified: false,
        warning: None,
        valid: validation.valid,
        missing: validation.missing,
    })
}

fn stat_root_entry(checkout: &CheckoutDir, name: &str) -> Result<Option<DesignStat>> {
    let component = filename_component(name)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe {
            libc::fstatat(
                checkout.fd.as_raw_fd(),
                component.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } < 0
        {
            let e = std::io::Error::last_os_error();
            return if e.kind() == std::io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(e.to_string())
            };
        }
        let st = unsafe { stat.assume_init() };
        if st.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(NOT_REGULAR.into());
        }
        if st.st_nlink != 1 {
            return Err(HARD_LINKED.into());
        }
        let nanos = st.st_mtime_nsec;
        let modified = UNIX_EPOCH
            .checked_add(std::time::Duration::new(
                u64::try_from(st.st_mtime).map_err(|e| e.to_string())?,
                nanos as u32,
            ))
            .ok_or("Invalid design timestamp.")?;
        #[allow(clippy::unnecessary_cast)]
        let key = FileKey {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            len: st.st_size as u64,
            mtime: (st.st_mtime as i64, st.st_mtime_nsec as i64),
            ctime: (st.st_ctime as i64, st.st_ctime_nsec as i64),
        };
        Ok(Some(DesignStat {
            len: st.st_size as u64,
            modified,
            key: Some(key),
        }))
    }
    #[cfg(not(unix))]
    {
        let _ = component;
        #[cfg(windows)]
        let path = checkout.pin.canonical.join(name);
        #[cfg(not(windows))]
        let path = checkout.canonical.join(name);
        #[cfg(windows)]
        let opened = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .access_mode(0x0080) // FILE_READ_ATTRIBUTES
                .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
                .open(&path)
        };
        #[cfg(not(windows))]
        let opened = open_no_follow(&path);
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        #[cfg(windows)]
        checkout.pin.verify(&file)?;
        let m = file.metadata().map_err(|e| e.to_string())?;
        if !m.is_file() {
            return Err(NOT_REGULAR.into());
        }
        if hard_linked_file(&file)? {
            return Err(HARD_LINKED.into());
        }
        Ok(Some(DesignStat {
            len: m.len(),
            modified: m.modified().map_err(|e| e.to_string())?,
            key: FileKey::of(&file, &m)?,
        }))
    }
}

fn open_root_entry(
    checkout: &CheckoutDir,
    name: &str,
) -> Result<std::io::Result<Option<fs::File>>> {
    let component = filename_component(name)?;
    #[cfg(unix)]
    let opened = {
        use std::os::fd::{AsRawFd, FromRawFd};
        let raw = unsafe {
            libc::openat(
                checkout.fd.as_raw_fd(),
                component.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(unsafe { fs::File::from_raw_fd(raw) })
        }
    };
    #[cfg(not(unix))]
    let opened = {
        let _ = component;
        #[cfg(windows)]
        let path = checkout.pin.canonical.join(name);
        #[cfg(not(windows))]
        let path = checkout.canonical.join(name);
        open_no_follow(&path)
    };
    let file = match opened {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ok(None)),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(NOT_REGULAR.into()),
        Err(e) => return Ok(Err(e)),
    };
    #[cfg(windows)]
    checkout.pin.verify(&file)?;
    Ok(Ok(Some(file)))
}

#[allow(dead_code)]
pub(crate) fn design_workspace_summary(root: &Path) -> Result<DesignWorkspaceSummary> {
    with_local_only(|| with_design_read_lock(root, || in_checkout(root, |checkout| {
        require_local_mount_in(checkout)?;
        let (doc, stat) = read_design_doc_with_stat_in(checkout)?;
        let design_doc_mtime_ms = (doc.exists && !doc.unverified)
            .then_some(stat)
            .flatten()
            .and_then(|s| super::epoch_ms(s.modified))
            .and_then(|ms| i64::try_from(ms).ok());
        let dir = open_design_dir_read(root)?;
        let has_tokens = DesignSystemPayload::has_valid_tokens_in(dir.as_ref())?;
        let mut artboard_hashes = Vec::new();
        if let Some(dir) = &dir {
            for name in live_artboard_names(dir)? {
                let Ok(Some(file)) = dir.open_file(&name) else { continue };
                let Ok(bytes) = read_file_bytes(file, &name, MAX_ARTBOARD) else { continue };
                if std::str::from_utf8(&bytes).is_ok() {
                    artboard_hashes.push((name, format!("{:x}", Sha256::digest(&bytes))));
                }
            }
        }
        let checkout_tok = checkout.token();
        let design_doc_content_hash = (doc.exists && !doc.unverified)
            .then(|| format!("{:x}", Sha256::digest(doc.content.as_bytes())));
        let design_doc_write_at = design_doc_content_hash
            .as_deref()
            .and_then(|hash| recorded_design_doc_write_at(&checkout_tok, hash, doc.modified));
        Ok(DesignWorkspaceSummary {
            has_design_doc: doc.exists,
            design_doc_valid: doc.valid,
            design_doc_modified: doc.modified,
            design_doc_mtime_ms,
            design_doc_write_at,
            design_doc_content_hash,
            design_doc_missing: doc.missing,
            has_tokens,
            artboard_count: artboard_hashes.len(),
            artboard_hashes,
            checkout_token: Some(checkout_tok),
        })
    })))
}
