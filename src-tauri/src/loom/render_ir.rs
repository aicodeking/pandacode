//! LMRS v1. All text is inert UTF-8, never markup. Only LinkCandidate can
//! designate a URL. Validate the same constraints on both wire boundaries.
use std::collections::HashMap;

use super::witness::WitnessStore;
use sha2::{Digest, Sha256};
use std::sync::Mutex;

// Bump for changes to compiler behavior or link policy, independently of wire version.
const POLICY_VERSION: u32 = 1;
type SegmentKey = ([u8; 32], u32);

#[derive(Default)]
pub struct SegmentCache(Mutex<WitnessStore<SegmentKey, Vec<u8>>>);

impl SegmentCache {
    pub fn compile(&self, markdown: &str) -> Result<(Vec<u8>, bool)> {
        if markdown.len() > MAX_INPUT_BYTES {
            return Err("markdown input too large");
        }
        let key = (Sha256::digest(markdown.as_bytes()).into(), POLICY_VERSION);
        let lock = || self.0.lock().map_err(|_| "render cache unavailable");
        if let Some(bytes) = lock()?.get(&key) {
            return Ok((bytes.clone(), false));
        }
        // Compile outside both cache and live-stream locks. Cache successes only.
        let bytes = compile(markdown)?;
        lock()?.insert(key, bytes.clone(), bytes.len());
        Ok((bytes, true))
    }
}

#[test]
fn cache_reuses_only_identical_successful_segments() {
    let cache = SegmentCache::default();
    let first = cache.compile("# Hello").unwrap();
    assert!(first.1);
    assert_eq!(cache.compile("# Hello").unwrap(), (first.0, false));
    assert!(cache.compile("# hello").unwrap().1);
    assert!(cache.compile("[x](javascript:bad)").is_err());
    assert!(cache.compile("[x](javascript:bad)").is_err());
}

const HEADER: &[u8; 8] = b"LMRS\x01\0\0\0";
const MAX_STRING: usize = 1 << 20;
const MAX_INPUT_BYTES: usize = 1_048_576;
const MAX_OPS: usize = 100_000;
const MAX_DEPTH: usize = 64;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    OpenAllowedTag(u8),
    Text(u32),
    Close,
    CodeTokens(u32, u32),
    LinkCandidate(u32, u32, u8),
    #[cfg(test)]
    ToolSummary {
        tool_name: u32,
        status: u32,
        summary: u32,
        output_bytes: u32,
        message_id: u64,
    },
    MathPlaceholder(u32, bool),
    #[cfg(test)]
    DeferredBody {
        message_id: u64,
        byte_len: u32,
        preview: u32,
    },
    #[cfg(test)]
    TurnBoundary(u32, u32),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RenderSegment {
    pub strings: Vec<String>,
    pub ops: Vec<Op>,
}

fn escape(bytes: &[u8]) -> Option<u8> {
    if bytes.len() != 3 || bytes[0] != b'%' {
        return None;
    }
    let hex = |b: u8| (b as char).to_digit(16).map(|v| v as u8);
    Some(hex(bytes[1])? * 16 + hex(bytes[2])?)
}

fn clean(s: &str) -> bool {
    !s.is_empty()
        && s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}') == s
        && !s.chars().any(char::is_control)
}

fn link_kind(href: &str) -> Result<u8> {
    if !clean(href) {
        return Err("unsafe link");
    }
    let lower = href.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        if reqwest::Url::parse(href).is_err()
            || href
                .as_bytes()
                .windows(3)
                .filter_map(escape)
                .any(|b| b.is_ascii_control())
        {
            return Err("unsafe URL");
        }
        return Ok(0);
    }
    let mut raw = href.as_bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    while !raw.is_empty() {
        if raw[0] == b'%' {
            decoded.push(raw.get(..3).and_then(escape).ok_or("bad file escape")?);
            raw = &raw[3..];
        } else {
            decoded.push(raw[0]);
            raw = &raw[1..];
        }
    }
    let path = std::str::from_utf8(&decoded).map_err(|_| "invalid file path")?;
    if !clean(path)
        || path.contains(':')
        || decoded.windows(3).any(|w| escape(w).is_some())
        || ["//", "\\\\", "/\\", "\\/"]
            .iter()
            .any(|p| path.starts_with(p))
        || path
            .split(['/', '\\'])
            .any(|part| part.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}') == "..")
    {
        return Err("unsafe file path");
    }
    Ok(1)
}

impl RenderSegment {
    fn validate(&self) -> Result<()> {
        if self.strings.len() > u32::MAX as usize
            || self.ops.len() > MAX_OPS
            || self.strings.iter().any(|s| s.len() > MAX_STRING)
        {
            return Err("LMRS size limit");
        }
        let get = |i: u32| self.strings.get(i as usize).ok_or("invalid string index");
        let mut depth = 0;
        for &op in &self.ops {
            match op {
                Op::OpenAllowedTag(tag) => {
                    if tag > 22 || depth == MAX_DEPTH {
                        return Err("invalid tag or depth");
                    }
                    depth += 1;
                }
                Op::Close => depth = depth.checked_sub(1).ok_or("extra close")?,
                #[cfg(test)]
                Op::DeferredBody { preview, .. } => {
                    get(preview)?;
                }
                Op::Text(s) | Op::MathPlaceholder(s, _) => {
                    get(s)?;
                }
                #[cfg(test)]
                Op::TurnBoundary(a, b) => {
                    get(a)?;
                    get(b)?;
                }
                Op::CodeTokens(a, b) => {
                    get(a)?;
                    get(b)?;
                }
                Op::LinkCandidate(a, b, kind) => {
                    get(a)?;
                    if link_kind(get(b)?)? != kind {
                        return Err("invalid link kind");
                    }
                }
                #[cfg(test)]
                Op::ToolSummary {
                    tool_name,
                    status,
                    summary,
                    ..
                } => {
                    get(tool_name)?;
                    get(status)?;
                    get(summary)?;
                }
            }
        }
        if depth != 0 {
            return Err("unclosed tag");
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = HEADER.to_vec();
        out.extend((self.strings.len() as u32).to_le_bytes());
        out.extend((self.ops.len() as u32).to_le_bytes());
        for s in &self.strings {
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s.as_bytes());
        }
        for &op in &self.ops {
            let mut emit = |opcode, fields: &[u32]| {
                out.push(opcode);
                for field in fields {
                    out.extend(field.to_le_bytes());
                }
            };
            match op {
                Op::OpenAllowedTag(tag) => out.extend([1, tag]),
                Op::Text(s) => emit(2, &[s]),
                Op::Close => out.push(3),
                Op::CodeTokens(a, b) => emit(4, &[a, b]),
                Op::LinkCandidate(a, b, kind) => {
                    emit(5, &[a, b]);
                    out.push(kind);
                }
                #[cfg(test)]
                Op::ToolSummary {
                    tool_name,
                    status,
                    summary,
                    output_bytes,
                    message_id,
                } => {
                    emit(6, &[tool_name, status, summary, output_bytes]);
                    out.extend(message_id.to_le_bytes());
                }
                Op::MathPlaceholder(tex, display) => {
                    emit(7, &[tex]);
                    out.push(display as u8);
                }
                #[cfg(test)]
                Op::DeferredBody {
                    message_id,
                    byte_len,
                    preview,
                } => {
                    out.push(8);
                    out.extend(message_id.to_le_bytes());
                    out.extend(byte_len.to_le_bytes());
                    out.extend(preview.to_le_bytes());
                }
                #[cfg(test)]
                Op::TurnBoundary(a, b) => emit(9, &[a, b]),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N]> {
    let (value, rest) = bytes.split_first_chunk().ok_or("truncated LMRS")?;
    *bytes = rest;
    Ok(*value)
}

#[test]
fn decoder_rejects_excess_operations() {
    let mut bytes = HEADER.to_vec();
    bytes.extend(1_u32.to_le_bytes());
    bytes.extend(((MAX_OPS + 1) as u32).to_le_bytes());
    bytes.extend(0_u32.to_le_bytes()); // One empty string.
    bytes.extend([2, 0, 0, 0, 0].repeat(MAX_OPS + 1)); // Text(0).
    assert_eq!(decode(&bytes).unwrap_err(), "too many operations");
}

#[cfg(test)]
pub fn decode(mut bytes: &[u8]) -> Result<RenderSegment> {
    if &take::<8>(&mut bytes)? != HEADER {
        return Err("invalid LMRS header");
    }
    let string_count = u32::from_le_bytes(take(&mut bytes)?);
    let op_count = u32::from_le_bytes(take(&mut bytes)?);
    if op_count as usize > MAX_OPS {
        return Err("too many operations");
    }
    let mut segment = RenderSegment::default();
    for _ in 0..string_count {
        let len = u32::from_le_bytes(take(&mut bytes)?) as usize;
        if len > MAX_STRING || len > bytes.len() {
            return Err("invalid string length");
        }
        segment.strings.push(
            std::str::from_utf8(&bytes[..len])
                .map_err(|_| "invalid UTF-8")?
                .into(),
        );
        bytes = &bytes[len..];
    }
    let word = |b: &mut &[u8]| take(b).map(u32::from_le_bytes);
    for _ in 0..op_count {
        segment.ops.push(match take::<1>(&mut bytes)?[0] {
            1 => Op::OpenAllowedTag(take::<1>(&mut bytes)?[0]),
            2 => Op::Text(word(&mut bytes)?),
            3 => Op::Close,
            4 => Op::CodeTokens(word(&mut bytes)?, word(&mut bytes)?),
            5 => Op::LinkCandidate(
                word(&mut bytes)?,
                word(&mut bytes)?,
                take::<1>(&mut bytes)?[0],
            ),
            6 => Op::ToolSummary {
                tool_name: word(&mut bytes)?,
                status: word(&mut bytes)?,
                summary: word(&mut bytes)?,
                output_bytes: word(&mut bytes)?,
                message_id: u64::from_le_bytes(take(&mut bytes)?),
            },
            7 => Op::MathPlaceholder(
                word(&mut bytes)?,
                match take::<1>(&mut bytes)?[0] {
                    0 => false,
                    1 => true,
                    _ => return Err("invalid math flag"),
                },
            ),
            8 => Op::DeferredBody {
                message_id: u64::from_le_bytes(take(&mut bytes)?),
                byte_len: word(&mut bytes)?,
                preview: word(&mut bytes)?,
            },
            9 => Op::TurnBoundary(word(&mut bytes)?, word(&mut bytes)?),
            _ => return Err("unknown opcode"),
        });
    }
    if !bytes.is_empty() {
        return Err("trailing LMRS bytes");
    }
    segment.validate()?;
    Ok(segment)
}

#[derive(Default)]
pub struct Compiler {
    segment: RenderSegment,
    indices: HashMap<String, u32>,
}

impl Compiler {
    fn intern(&mut self, s: &str) -> Result<u32> {
        if s.len() > MAX_STRING {
            return Err("string too long");
        }
        if let Some(&id) = self.indices.get(s) {
            return Ok(id);
        }
        let id = u32::try_from(self.segment.strings.len()).map_err(|_| "too many strings")?;
        self.segment.strings.push(s.into());
        self.indices.insert(s.into(), id);
        Ok(id)
    }

    fn emit(&mut self, op: Op) -> Result<()> {
        if self.segment.ops.len() >= MAX_OPS {
            return Err("too many operations");
        }
        self.segment.ops.push(op);
        Ok(())
    }
    fn open(&mut self, tag: u8) -> Result<()> {
        self.emit(Op::OpenAllowedTag(tag))
    }
    fn close(&mut self) -> Result<()> {
        self.emit(Op::Close)
    }
    fn text(&mut self, s: &str) -> Result<()> {
        if !s.is_empty() {
            let id = self.intern(s)?;
            self.emit(Op::Text(id))?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn tool_summary(
        &mut self,
        name: &str,
        status: &str,
        summary: &str,
        output_bytes: u32,
        message_id: u64,
    ) -> Result<()> {
        let tool_name = self.intern(name)?;
        let status = self.intern(status)?;
        let summary = self.intern(summary)?;
        self.emit(Op::ToolSummary {
            tool_name,
            status,
            summary,
            output_bytes,
            message_id,
        })
    }

    fn inline(&mut self, mut s: &str, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err("nesting limit");
        }
        let mut literal = 0;
        let mut links_exhausted = false;
        while let Some(pos) = s[literal..].find(['[', '`', '*', '_', '~', '$']) {
            let start = literal + pos;
            let rest = &s[start..];
            literal = start + 1;
            if let Some(after_open) = rest.strip_prefix('[') {
                if links_exhausted {
                    continue;
                }
                let Some(end) = after_open.find(['[', ']']) else {
                    break;
                };
                let Some(target) = after_open[end..].strip_prefix("](") else {
                    continue;
                };
                let Some((href, tail)) = target.split_once(')') else {
                    // No later link in this inline span can close. Keep parsing
                    // other markup without scanning this suffix again.
                    links_exhausted = true;
                    continue;
                };
                let kind = link_kind(href)?;
                self.text(&s[..start])?;
                let label = self.intern(&after_open[..end])?;
                let href = self.intern(href)?;
                self.emit(Op::LinkCandidate(label, href, kind))?;
                s = tail;
            } else {
                let Some((mark, tag)) = [
                    ("**", 1),
                    ("__", 1),
                    ("*", 2),
                    ("_", 2),
                    ("`", 3),
                    ("~~", 21),
                    ("$$", 0),
                    ("$", 0),
                ]
                .into_iter()
                .find(|(m, _)| rest.starts_with(m)) else {
                    continue;
                };
                let Some((body, tail)) = rest[mark.len()..].split_once(mark) else {
                    continue;
                };
                if body.is_empty() {
                    continue;
                }
                self.text(&s[..start])?;
                if tag == 0 {
                    let tex = self.intern(body)?;
                    self.emit(Op::MathPlaceholder(tex, mark == "$$"))?;
                } else {
                    self.open(tag)?;
                    if tag == 3 {
                        self.text(body)?;
                    } else {
                        self.inline(body, depth + 1)?;
                    }
                    self.close()?;
                }
                s = tail;
            }
            literal = 0;
        }
        self.text(s)
    }

    fn row(&mut self, line: &str, cell: u8) -> Result<()> {
        self.open(18)?;
        for value in cells(line) {
            self.open(cell)?;
            self.inline(value, 4)?;
            self.close()?;
        }
        self.close()?;
        Ok(())
    }

    /// Settled block subset. Unrecognized syntax (including HTML) stays text.
    pub fn markdown(&mut self, markdown: &str) -> Result<()> {
        let mut lines = markdown.lines().peekable();
        let mut paragraph = false;
        while let Some(raw) = lines.next() {
            let line = raw.trim();
            let fence = ["```", "~~~"].into_iter().find(|f| line.starts_with(f));
            let heading = line
                .split_once(' ')
                .filter(|(h, _)| (1..=4).contains(&h.len()) && h.bytes().all(|c| c == b'#'));
            let table = line.contains('|')
                && lines.peek().is_some_and(|sep| {
                    sep.contains('|')
                        && cells(sep).all(|cell| {
                            let dashes = cell.trim_matches(':');
                            dashes.len() >= 3 && dashes.bytes().all(|b| b == b'-')
                        })
                });
            let rule = matches!(line, "---" | "***" | "___");
            let list = list_item(line);
            let quote = line.strip_prefix('>');
            if !line.is_empty()
                && fence.is_none()
                && heading.is_none()
                && !table
                && !rule
                && list.is_none()
                && quote.is_none()
            {
                if paragraph {
                    self.text("\n")?;
                } else {
                    self.open(0)?;
                    paragraph = true;
                }
                self.inline(line, 1)?;
                if raw.ends_with("  ") {
                    self.open(14)?;
                    self.close()?;
                }
                continue;
            }
            if paragraph {
                self.close()?;
                paragraph = false;
            }
            if let Some(mark) = fence {
                let language = self.intern(line[mark.len()..].trim())?;
                let mut body = String::new();
                for part in lines.by_ref() {
                    if part.trim() == mark {
                        break;
                    }
                    body.push_str(part);
                    body.push('\n');
                    if body.len() > MAX_STRING {
                        return Err("code block too large");
                    }
                }
                let code = self.intern(&body)?;
                self.emit(Op::CodeTokens(language, code))?;
            } else if let Some((marks, body)) = heading {
                self.open(8 + marks.len() as u8)?;
                self.inline(body, 1)?;
                self.close()?;
            } else if table {
                lines.next();
                self.open(15)?;
                self.open(16)?;
                self.row(line, 19)?;
                self.close()?;
                self.open(17)?;
                while let Some(row) = lines.next_if(|r| r.contains('|')) {
                    self.row(row, 20)?;
                }
                self.close()?;
                self.close()?;
            } else if rule {
                self.open(13)?;
                self.close()?;
            } else if let Some((tag, mut body)) = list {
                self.open(tag)?;
                loop {
                    self.open(7)?;
                    self.inline(body, 2)?;
                    self.close()?;
                    let Some((_, next)) = lines
                        .peek()
                        .and_then(|s| list_item(s.trim()))
                        .filter(|(t, _)| *t == tag)
                    else {
                        break;
                    };
                    body = next;
                    lines.next();
                }
                self.close()?;
            } else if let Some(body) = quote {
                self.open(8)?;
                self.inline(body.trim(), 1)?;
                self.close()?;
            }
        }
        if paragraph {
            self.close()?;
        }
        Ok(())
    }

    pub fn finish(self) -> Result<RenderSegment> {
        self.segment.validate()?;
        Ok(self.segment)
    }
}

fn cells(line: &str) -> impl Iterator<Item = &str> {
    line.trim().trim_matches('|').split('|').map(str::trim)
}

fn list_item(line: &str) -> Option<(u8, &str)> {
    let (marker, body) = line.split_once(' ')?;
    if matches!(marker, "-" | "*" | "+") {
        return Some((5, body));
    }
    let number = marker.strip_suffix('.')?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some((6, body))
}

pub fn compile(markdown: &str) -> Result<Vec<u8>> {
    if markdown.len() > MAX_INPUT_BYTES {
        return Err("markdown input too large");
    }
    let mut compiler = Compiler::default();
    compiler.markdown(markdown)?;
    compiler.finish()?.encode()
}
