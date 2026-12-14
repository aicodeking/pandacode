//! Tag scanning and attribute rewriting, URL neutralisation and CSS escape decoding.
use super::*;

/// One attribute of a tag: byte ranges of its name, separator and value in the tag.
pub(in super::super) struct TagAttr {
    pub(in super::super) name: std::ops::Range<usize>,
    pub(in super::super) separator: std::ops::Range<usize>,
    pub(in super::super) value: std::ops::Range<usize>,
}

/// HTML whitespace inside a tag (CR counts: the parser normalises it to LF first).
pub(in super::super) fn tag_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// Scans the tag opening at `start` (`<` then a letter, or `</` then a letter) the way the
/// HTML tokenizer does: a quote opens a value only straight after `=`, an unquoted value
/// runs to whitespace or `>`, and the tag ends at the first `>` outside a quoted value (or
/// at the end of input). Returns the end of the tag, its valued attributes and the valueless
/// attributes a later pass may strip (autofocus, URL and reserved `data-pandacode-*` names),
/// plus whether the tag ended with `>` (false at EOF). On an end tag the attributes are only
/// scanned past to find the end; callers never emit or judge them.
pub(in super::super) fn scan_tag(html: &str, start: usize) -> (usize, Vec<TagAttr>, bool) {
    scan_tag_with(html, start, |lower| {
        let local = lower.rsplit(':').next().unwrap_or_default();
        autofocus_attr(lower)
            || URL_ATTRS.contains(&local)
            || lower.starts_with("data-pandacode-")
            || local.starts_with("data-pandacode-")
    })
}

/// [`scan_tag`], keeping each valueless attribute whose lowercase name `valueless` accepts.
pub(super) fn scan_tag_with(
    html: &str,
    start: usize,
    valueless: impl Fn(&str) -> bool,
) -> (usize, Vec<TagAttr>, bool) {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut at = start + 1 + usize::from(bytes.get(start + 1) == Some(&b'/'));
    while at < len && !tag_space(bytes[at]) && !matches!(bytes[at], b'/' | b'>') {
        at += 1;
    }
    let mut attrs = Vec::new();
    loop {
        while at < len && (tag_space(bytes[at]) || bytes[at] == b'/') {
            at += 1;
        }
        if at >= len {
            return (len, attrs, false);
        }
        if bytes[at] == b'>' {
            return (at + 1, attrs, true);
        }
        // The first character of a name may be anything left, even `=`.
        let name_start = at;
        at += 1;
        while at < len && !tag_space(bytes[at]) && !matches!(bytes[at], b'/' | b'>' | b'=') {
            at += 1;
        }
        let name = name_start..at;
        let mut next = at;
        while next < len && tag_space(bytes[next]) {
            next += 1;
        }
        if bytes.get(next) != Some(&b'=') {
            if valueless(&html[name.clone()].to_ascii_lowercase()) {
                attrs.push(TagAttr {
                    name: name.clone(),
                    separator: at..at,
                    value: at..at,
                });
            }
            at = next;
            continue;
        }
        next += 1;
        while next < len && tag_space(bytes[next]) {
            next += 1;
        }
        let value_end = match bytes.get(next) {
            Some(&quote @ (b'"' | b'\'')) => html[next + 1..]
                .find(char::from(quote))
                .map_or(len, |offset| next + offset + 2),
            Some(b'>') | None => next,
            Some(_) => {
                let mut end = next;
                while end < len && !tag_space(bytes[end]) && bytes[end] != b'>' {
                    end += 1;
                }
                end
            }
        };
        attrs.push(TagAttr {
            name: name.clone(),
            separator: name.end..next,
            value: next..value_end,
        });
        at = value_end;
    }
}

/// Applies [`sanitize_attr`] to the attributes of every start tag and leaves text and bogus
/// comments (`<!…>`, `<?…>`, `</ …>`) as written, so visible copy such as `online=yes` is
/// never mistaken for a handler. End tags are emitted bare as `</name>`: browsers ignore
/// end-tag attributes, so they never carry or are judged by them, and foreign-content
/// tracking stays 1-to-1 with the emitted closing tags. Bogus comments end at their first
/// `>`, like the browser's, so no real tag starts inside one. Stylesheet text is skipped
/// here and handled separately as CSS.
#[cfg(test)]
pub(in super::super) fn sanitize_tag_attrs(html: &str) -> String {
    map_tag_attrs(html, |tag, name, separator, value| {
        sanitize_attr(tag, name, separator, value, None)
    })
}

pub(super) fn map_tag_attrs(html: &str, map: impl FnMut(&str, &str, &str, &str) -> String) -> String {
    map_tags(html, |_, _| true, map, |_| None)
}

/// [`map_tag_attrs`], and also: a start tag `keep_start_tag` refuses (by lowercase name, also
/// given the whole tag's text) is dropped with its attributes, and `map_sheet` may rewrite a stylesheet's text, which it sees
/// before its own tag's attributes.
pub(super) fn map_tags(
    html: &str,
    mut keep_start_tag: impl FnMut(&str, &str) -> bool,
    mut map: impl FnMut(&str, &str, &str, &str) -> String,
    mut map_sheet: impl FnMut(&str) -> Option<String>,
) -> String {
    let bytes = html.as_bytes();
    let sheets = style_blocks(html);
    let mut out = String::with_capacity(html.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(offset) = html[from..].find('<') {
        let start = from + offset;
        let closing = bytes.get(start + 1) == Some(&b'/');
        let letter = bytes
            .get(start + 1 + usize::from(closing))
            .is_some_and(u8::is_ascii_alphabetic);
        if letter {
            let (end, attrs, closed) = scan_tag(html, start);
            if !closed {
                // Drop incomplete tags at EOF so an unterminated quoted CSS/URL attribute
                // cannot survive sanitization or reassemble under later markup.
                out.push_str(&html[copied..start]);
                copied = end;
                from = end;
                continue;
            }
            let tag = html[start + 1 + usize::from(closing)..end]
                .split(|c: char| c.is_ascii() && (tag_space(c as u8) || matches!(c, '/' | '>')))
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            out.push_str(&html[copied..start]);
            // End tags never carry attributes into decisions (HTML ignores end-tag
            // attributes) and are always emitted bare, so foreign-content tracking stays
            // 1-to-1 with the emitted closing tags.
            if closing {
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
                copied = end;
                from = end;
                continue;
            }
            if !keep_start_tag(&tag, &html[start..end]) {
                copied = end;
                from = end;
                continue;
            }
            let sheet = sheets
                .binary_search_by_key(&start, |sheet| sheet.open)
                .ok()
                .map(|index| &sheets[index])
                .filter(|sheet| sheet.css.start == end);
            let mapped_sheet = sheet.and_then(|sheet| map_sheet(&html[sheet.css.clone()]));
            let mut kept = start;
            for attr in attrs {
                let before = &html[kept..attr.name.start];
                let value = &html[attr.value.clone()];
                let mapped = map(
                    &tag,
                    &html[attr.name.clone()],
                    &html[attr.separator.clone()],
                    value,
                );
                out.push_str(
                    if mapped.is_empty()
                        && attr.separator.is_empty()
                        && html[attr.name.clone()]
                            .rsplit(':')
                            .next()
                            .is_some_and(|name| name.eq_ignore_ascii_case("href"))
                    {
                        before.trim_end_matches(|c: char| c.is_ascii_whitespace())
                    } else {
                        before
                    },
                );
                out.push_str(&mapped);
                kept = attr.value.end;
            }
            out.push_str(&html[kept..end]);
            copied = end;
            from = end;
            if let Some(sheet) = sheet {
                from = sheet.css.end;
                if let Some(css) = mapped_sheet {
                    out.push_str(&css);
                    copied = sheet.css.end;
                }
            }
        } else if matches!(bytes.get(start + 1), Some(b'!' | b'?')) || closing {
            from = html[start + 1..]
                .find('>')
                .map_or(html.len(), |offset| start + offset + 2);
        } else {
            from = start + 1;
        }
    }
    out.push_str(&html[copied..]);
    out
}

/// Empties every URL attribute value that is not `data:` or `#`, wherever it sits: inside
/// another attribute's quotes, in text, anywhere. [`sanitize_tag_attrs`] reads quotes, so
/// `<b title="<img src=http://…>">` keeps an `<img src>` (live if the browser reads that
/// text as raw text) inside a value; this pass does not depend on quote parsing. Values stop at markup boundaries, and each whole match is
/// consumed once so repeated allowed assignments cannot cause quadratic rescanning.
#[cfg(test)]
pub(crate) fn neutralise_urls(html: &str) -> String {
    filter_url_attributes(html, safe_preview_url)
}

pub(super) fn filter_url_attributes(html: &str, mut keep: impl FnMut(&str, bool) -> bool) -> String {
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':');
    let mut out = String::with_capacity(html.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(caps) = URL_ASSIGN.captures_at(html, from) {
        let whole = caps.get(0).expect("match");
        let start = whole.end();
        let bytes = html.as_bytes();
        let quote = bytes
            .get(start)
            .copied()
            .filter(|b| matches!(b, b'\'' | b'"'));
        let quoted_end = quote.and_then(|quote| {
            html[start + 1..]
                .find(['<', char::from(quote)])
                .and_then(|offset| {
                    let at = start + 1 + offset;
                    (bytes[at] == quote).then_some(at + 1)
                })
        });
        // Quoted attributes can contain whitespace and `>`; a `<` must expose
        // any nested markup to the next scan. Unterminated quotes use the same
        // bare-value fallback as the original sanitizer.
        let end = quoted_end.unwrap_or_else(|| {
            start
                + bytes[start..]
                    .iter()
                    .position(|b| b.is_ascii_whitespace() || matches!(b, b'<' | b'>'))
                    .unwrap_or(bytes.len() - start)
        });
        let starts_name = !html[..whole.start()]
            .chars()
            .next_back()
            .is_some_and(name_char);
        if starts_name && !keep(&html[start..end], fragment_attr(&caps[1])) {
            out.push_str(&html[copied..whole.start()]);
            out.push_str(&caps[1]);
            out.push_str(&caps[2]);
            out.push_str("\"\"");
            copied = end;
        }
        from = end;
    }
    out.push_str(&html[copied..]);
    out
}

/// Resolve CSS escapes before inspecting loader names. Harmless escapes become Unicode,
/// while escaped `url`/`@import` spellings are exposed to the same filters as plain CSS.
pub(in super::super) fn decode_css_escapes(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            hex.push(chars.next().unwrap());
        }
        if !hex.is_empty() {
            if chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                let whitespace = chars.next();
                if whitespace == Some('\r') && chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            let decoded = u32::from_str_radix(&hex, 16)
                .ok()
                .and_then(char::from_u32)
                .filter(|c| *c != '\0')
                .unwrap_or('�');
            out.push(decoded);
        } else if let Some(c) = chars.next() {
            if c != '\n' && c != '\r' && c != '\u{c}' {
                out.push(c);
            }
        }
    }
    out
}
