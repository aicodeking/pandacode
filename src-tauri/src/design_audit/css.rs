//! Style sources for the audit: theme blocks, hidden-character checks, entity decoding,
//! attribute lookups and declaration merges.
use super::*;

pub(super) static STYLE: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)<style\b[^>]*>(.*?)</style\s*>"));
pub(super) static ROOT_VARS: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)([^{}]+)\{([^{}]*)\}"));

pub(super) static DARK_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    re(r#"prefers-color-scheme\s*:\s*dark\b|\.dark\b|data-theme\s*=\s*["']?dark\b"#)
});
pub(super) static LIGHT_BLOCK: LazyLock<Regex> =
    LazyLock::new(|| re(r#"prefers-color-scheme\s*:\s*light\b|data-theme\s*=\s*["']?light\b"#));

/// Leaf declarations retain their enclosing media/theme context. An iterative walker
/// avoids recursion on deeply nested, untrusted stylesheets; strings are opaque.
pub(in super::super) struct SourceBlock {
    pub header: String,
    pub body: String,
    pub theme: Option<&'static str>,
    pub depth: usize,
}
pub(in super::super) fn source_blocks(source: &str, commas: bool) -> Vec<SourceBlock> {
    struct Frame {
        block: SourceBlock,
        chunk: usize,
    }
    let clean = re(r"(?s)/\*.*?\*/").replace_all(source, "");
    let source = clean.as_ref();
    let mut stack: Vec<Frame> = Vec::new();
    let mut blocks = Vec::new();
    let (mut start, mut quote, mut escaped, mut depth) = (0, None, false, 0usize);
    for (i, c) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '{' if depth == 0 => {
                let header = source[start..i].trim().to_owned();
                if let Some(parent) = stack.last_mut() {
                    parent.block.body.push_str(&source[parent.chunk..start]);
                }
                let lower = header.to_ascii_lowercase();
                let inherited = stack.last().and_then(|f| f.block.theme);
                let rule_depth = stack.len();
                let theme = if DARK_BLOCK.is_match(&lower) {
                    Some("dark")
                } else if LIGHT_BLOCK.is_match(&lower) {
                    Some("light")
                } else {
                    inherited
                };
                stack.push(Frame {
                    block: SourceBlock {
                        header,
                        body: String::new(),
                        theme,
                        depth: rule_depth,
                    },
                    chunk: i + 1,
                });
                start = i + 1;
            }
            '}' if depth == 0 => {
                if let Some(mut frame) = stack.pop() {
                    frame.block.body.push_str(&source[frame.chunk..i]);
                    blocks.push(frame.block);
                    if let Some(parent) = stack.last_mut() {
                        parent.chunk = i + 1;
                    }
                }
                start = i + 1;
            }
            ';' if depth == 0 => start = i + 1,
            ',' if depth == 0 && commas => start = i + 1,
            _ => {}
        }
    }
    blocks
}

/// Decode only once so a displayed literal like `&amp;#x202e;` stays ordinary text.
pub(super) fn decoded_text_has_hidden_characters(source: &str) -> bool {
    if !source.contains('&') {
        return false;
    }
    let mut decoded = String::with_capacity(source.len());
    let mut rest = source;
    while let Some((text, tail)) = rest.split_once('&') {
        decoded.push_str(text);
        if let Some((character, consumed)) =
            super::super::screenshot::decode_audit_reference(tail).or_else(|| hidden_named_reference(tail))
        {
            decoded.push(character);
            rest = &tail[consumed..];
        } else {
            decoded.push('&');
            rest = tail;
        }
    }
    decoded.push_str(rest);
    super::super::has_disallowed_invisible(&decoded, true)
}

pub(super) fn hidden_named_reference(tail: &str) -> Option<(char, usize)> {
    let end = tail
        .bytes()
        .take(24)
        .take_while(u8::is_ascii_alphanumeric)
        .count();
    let name = &tail[..end];
    let semicolon = tail.as_bytes().get(end) == Some(&b';');
    let character = match name {
        "shy" if semicolon || !tail[end..].starts_with('=') => '\u{00ad}',
        _ if !semicolon => return None,
        "rlm" => '\u{200f}',
        "lrm" => '\u{200e}',
        "zwj" => '\u{200d}',
        "zwnj" => '\u{200c}',
        "ZeroWidthSpace"
        | "NegativeMediumSpace"
        | "NegativeThickSpace"
        | "NegativeThinSpace"
        | "NegativeVeryThinSpace" => '\u{200b}',
        "NoBreak" => '\u{2060}',
        "ApplyFunction" | "af" => '\u{2061}',
        "InvisibleTimes" | "it" => '\u{2062}',
        "InvisibleComma" | "ic" => '\u{2063}',
        // The second code point of these named math symbols is U+FE00.
        "caps" | "cups" | "gesl" | "gvertneqq" | "gvnE" | "lates" | "lesg" | "lvertneqq"
        | "lvnE" | "smtes" | "sqcaps" | "sqcups" | "varsubsetneq" | "varsubsetneqq"
        | "varsupsetneq" | "varsupsetneqq" | "vsubnE" | "vsubne" | "vsupnE" | "vsupne" => {
            '\u{fe00}'
        }
        _ => return None,
    };
    Some((character, end + usize::from(semicolon)))
}

pub(super) fn html_has_hidden_characters(html: &str) -> bool {
    if super::super::has_disallowed_invisible(html, true) {
        return true;
    }
    let mut start = 0;
    for raw in RAW_NO_ENTITIES.find_iter(html) {
        if decoded_text_has_hidden_characters(&html[start..raw.start()]) {
            return true;
        }
        // References in an opening tag's attributes are decoded even when its body is raw text.
        if !raw.as_str().starts_with("<!--")
            && TAGS
                .find(raw.as_str())
                .is_some_and(|tag| decoded_text_has_hidden_characters(tag.as_str()))
        {
            return true;
        }
        start = raw.end();
    }
    decoded_text_has_hidden_characters(&html[start..])
}

/// Decode once, with ampersand last so an escaped reference stays literal.
pub(in super::super) fn decode_style_entities(style: &str) -> String {
    style
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub(in super::super) fn attr(attrs: &str, name: &str) -> Option<String> {
    ATTR.captures_iter(attrs)
        .find(|c| c[1].eq_ignore_ascii_case(name))
        .map(|c| {
            (2..=4)
                .find_map(|i| c.get(i).map(|m| m.as_str().to_owned()))
                .unwrap_or_default()
        })
}

/// Attribute matches consume complete quoted values, so text inside a title cannot
/// masquerade as another attribute during a surgical source patch.
pub(in super::super) fn attribute_ranges(attrs: &str, name: &str) -> Vec<std::ops::Range<usize>> {
    ATTR.captures_iter(attrs)
        .filter(|c| c[1].eq_ignore_ascii_case(name))
        .map(|c| c.get(0).unwrap().range())
        .collect()
}

/// Split declarations only at top level; quoted content and functions may contain `;`.
pub(in super::super) fn merge_style(existing: &str, patch: &str) -> Result<String, String> {
    fn declarations(css: &str) -> Result<Vec<(String, String)>, String> {
        let mut parts = Vec::new();
        let (mut start, mut depth, mut quote, mut escaped) = (0, 0usize, None, false);
        let mut comment = false;
        let mut chars = css.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if comment {
                if c == '*' && chars.peek().is_some_and(|(_, c)| *c == '/') {
                    chars.next();
                    comment = false;
                }
                continue;
            }
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                }
                continue;
            }
            if c == '/' && chars.peek().is_some_and(|(_, c)| *c == '*') {
                chars.next();
                comment = true;
                continue;
            }
            match c {
                '\'' | '"' => quote = Some(c),
                '(' | '[' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                ';' if depth == 0 => {
                    parts.push(&css[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        if quote.is_some() || depth != 0 || comment || escaped {
            return Err(
                "Style declarations have an unterminated string, comment or function.".into(),
            );
        }
        parts.push(&css[start..]);
        parts
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .map(|part| {
                let (key, value) = part
                    .split_once(':')
                    .ok_or("Style declarations require property:value.")?;
                let key = key.trim();
                if key.is_empty() {
                    return Err("Style property is empty.".into());
                }
                let normalized = if key.starts_with("--") {
                    key.into()
                } else {
                    key.to_ascii_lowercase()
                };
                Ok((normalized, format!("{key}:{}", value.trim())))
            })
            .collect()
    }
    let mut merged = declarations(existing)?;
    for (key, declaration) in declarations(patch)? {
        merged.retain(|(old, _)| *old != key);
        merged.push((key, declaration));
    }
    Ok(merged
        .into_iter()
        .map(|(_, declaration)| declaration)
        .collect::<Vec<_>>()
        .join(";"))
}
