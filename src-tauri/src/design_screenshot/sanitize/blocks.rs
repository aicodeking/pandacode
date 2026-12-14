//! Foreign-content scanning, style and raw-text blocks, blocked elements and the sanitizer pass.
use super::*;

/// Possible HTML integration points and MathML text integration points. The HTML parser
/// handles a start tag inside SVG `<title>`, `<desc>` or `<foreignObject>` as HTML. An end
/// tag may then be ignored, so the scanner conservatively applies foreign style rules
/// from that point on.
pub(super) const FOREIGN_INTEGRATION_POINTS: &[&str] = &[
    "foreignobject",
    "desc",
    "title",
    "annotation-xml",
    "mi",
    "mo",
    "mn",
    "ms",
    "mtext",
];
/// Open `<svg>`/`<math>` elements tracked before the rest is simply treated as foreign.
pub(super) const FOREIGN_STACK_LIMIT: usize = 256;

/// Open SVG/MathML elements as seen from tag tokens. `sticky` means the tokens can no
/// longer be trusted to match the parser, so everything after stays foreign (which only
/// ever drops more).
#[derive(Default)]
pub(in super::super) struct ForeignScan {
    pub(super) stack: Vec<bool>,
    pub(super) sticky: bool,
}

impl ForeignScan {
    pub(in super::super) fn foreign(&self) -> bool {
        self.sticky || !self.stack.is_empty()
    }

    pub(in super::super) fn tag(&mut self, name: &str, closing: bool, self_closing: bool) {
        if !closing && !self.stack.is_empty() && FOREIGN_INTEGRATION_POINTS.contains(&name) {
            self.sticky = true;
        }
        let is_svg = name == "svg";
        if !is_svg && name != "math" {
            return;
        }
        if !closing {
            if self_closing {
                return;
            }
            if self.stack.len() >= FOREIGN_STACK_LIMIT {
                self.sticky = true;
            } else {
                self.stack.push(is_svg);
            }
        } else if self.stack.contains(&is_svg) {
            // Only the innermost open element may close: one further out may meet a
            // breakout the tokens can't model, so the rest of the document stays foreign.
            if self.stack.last() == Some(&is_svg) {
                self.stack.pop();
            } else {
                self.sticky = true;
            }
        }
    }

    /// Feeds every tag in `text` (which holds no `<style>` block) as the HTML tokenizer
    /// reads it. Bogus comments, declarations and a tag cut off by the end of the text
    /// could hide or swallow an end tag, so they make the rest foreign.
    pub(super) fn scan(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let mut at = 0;
        while !self.sticky {
            let Some(offset) = bytes[at..].iter().position(|b| *b == b'<') else {
                return;
            };
            let open = at + offset;
            let next = bytes.get(open + 1).copied();
            let (closing, name_start) = match next {
                Some(b) if b.is_ascii_alphabetic() => (false, open + 1),
                Some(b'/') => match bytes.get(open + 2) {
                    Some(b) if b.is_ascii_alphabetic() => (true, open + 2),
                    Some(b'>') => {
                        at = open + 3;
                        continue;
                    }
                    _ => {
                        self.sticky = true;
                        return;
                    }
                },
                Some(b'!' | b'?') | None => {
                    self.sticky = true;
                    return;
                }
                Some(_) => {
                    at = open + 1;
                    continue;
                }
            };
            let name_end = bytes[name_start..]
                .iter()
                .position(|b| tag_space(*b) || matches!(b, b'/' | b'>'))
                .map_or(bytes.len(), |n| name_start + n);
            let Some((end, self_closing)) = tag_end(bytes, name_end) else {
                self.sticky = true;
                return;
            };
            let name = text[name_start..name_end].to_ascii_lowercase();
            self.tag(&name, closing, self_closing);
            at = end;
        }
    }
}

/// The end of a tag whose name ends at `from`, following the HTML tokenizer's attribute
/// states, and whether it is self-closing; `None` when the text ends first.
pub(super) fn tag_end(bytes: &[u8], from: usize) -> Option<(usize, bool)> {
    #[derive(Clone, Copy)]
    enum State {
        BeforeName,
        Name,
        AfterName,
        BeforeValue,
        Quoted(u8),
        AfterQuoted,
        Unquoted,
        SelfClosing,
    }
    let space = tag_space;
    let mut state = State::BeforeName;
    let mut at = from;
    while let Some(&b) = bytes.get(at) {
        at += 1;
        state = match (state, b) {
            (State::Quoted(q), _) if b == q => State::AfterQuoted,
            (State::Quoted(q), _) => State::Quoted(q),
            (State::SelfClosing, b'>') => return Some((at, true)),
            (_, b'>') => return Some((at, false)),
            (State::Unquoted, _) if space(b) => State::BeforeName,
            (State::Unquoted, _) => State::Unquoted,
            (State::BeforeValue, b'"' | b'\'') => State::Quoted(b),
            (State::BeforeValue, _) if space(b) => State::BeforeValue,
            (State::BeforeValue, _) => State::Unquoted,
            (State::Name | State::AfterName, b'=') => State::BeforeValue,
            (State::Name | State::AfterName, _) if space(b) => State::AfterName,
            (State::BeforeName | State::AfterQuoted | State::SelfClosing, _) if space(b) => {
                State::BeforeName
            }
            (_, b'/') => State::SelfClosing,
            (State::BeforeName | State::SelfClosing, b'=') => State::Name,
            _ => State::Name,
        };
    }
    None
}

pub(in super::super) struct StyleBlock {
    pub(in super::super) open: usize,
    pub(in super::super) css: std::ops::Range<usize>,
    pub(in super::super) end: usize,
    pub(super) foreign: bool,
}

macro_rules! raw_text_end {
    ($name:ident, $tag:literal) => {
        static $name: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| pattern(concat!(r"(?i)</", $tag, r"[\t\n\x0c\r />]")));
    };
}
raw_text_end!(TEXTAREA_END, "textarea");
raw_text_end!(TITLE_END, "title");
raw_text_end!(XMP_END, "xmp");
raw_text_end!(NOEMBED_END, "noembed");
raw_text_end!(NOFRAMES_END, "noframes");
raw_text_end!(NOSCRIPT_END, "noscript");
raw_text_end!(STYLE_END, "style");
raw_text_end!(SCRIPT_END, "script");
raw_text_end!(IFRAME_END, "iframe");

pub(super) fn raw_end(html: &str, from: usize, close: &regex::Regex) -> (usize, usize) {
    if let Some(candidate) = close.find(&html[from..]) {
        let start = from + candidate.start();
        let name_end = from + candidate.end() - 1;
        if let Some((end, _)) = tag_end(html.as_bytes(), name_end) {
            return (start, end);
        }
        // An unterminated quote consumes the rest, including later close spellings.
    }
    (html.len(), html.len())
}

/// Locate style elements by tag boundaries. A spelling inside a quoted attribute,
/// comment or HTML raw-text element never consumes a real stylesheet that follows it.
pub(in super::super) fn style_blocks(html: &str) -> Vec<StyleBlock> {
    scan_styles(html).0
}

/// The tags of self-closing `<style />` elements in SVG or MathML. The parser makes them
/// empty elements, but Chrome's preload scanner (which does not model foreign content)
/// reads the text after one as a stylesheet and fetches any `@import` in it.
pub(super) fn foreign_empty_styles(html: &str) -> Vec<std::ops::Range<usize>> {
    scan_styles(html).1
}

/// Rewrites every self-closing foreign `<style />` as `<style></style>`: the same empty
/// element to the parser, and a closed one to the preload scanner, so the text after it
/// stays text.
pub(super) fn close_foreign_empty_styles(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    for tag in foreign_empty_styles(html) {
        out.push_str(&html[copied..tag.start]);
        out.push_str("<style></style>");
        copied = tag.end;
    }
    out.push_str(&html[copied..]);
    out
}

pub(super) fn scan_styles(html: &str) -> (Vec<StyleBlock>, Vec<std::ops::Range<usize>>) {
    let bytes = html.as_bytes();
    let mut scan = ForeignScan::default();
    let mut from = 0;
    let mut sheets = Vec::new();
    let mut empty = Vec::new();
    while let Some(offset) = html[from..].find('<') {
        let open = from + offset;
        from = open + 1;
        let next = bytes.get(from);
        let closing = next == Some(&b'/');
        let name_start = from + usize::from(closing);
        if !bytes.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
            if matches!(next, Some(b'!' | b'?')) || closing {
                let rest = &html[from..];
                let end = if rest.starts_with("!--") {
                    HTML_COMMENT.find(&html[open..]).map(|m| open + m.end())
                } else {
                    rest.find('>').map(|offset| from + offset + 1)
                };
                if !rest.starts_with("!--") {
                    scan.scan(&html[open..end.unwrap_or(html.len())]);
                }
                from = end.unwrap_or(html.len());
            }
            continue;
        }
        let name_end = bytes[name_start..]
            .iter()
            .position(|b| tag_space(*b) || matches!(b, b'/' | b'>'))
            .map_or(bytes.len(), |n| name_start + n);
        let Some((end, self_closing)) = tag_end(bytes, name_end) else {
            break;
        };
        let name = html[name_start..name_end].to_ascii_lowercase();
        from = end;
        if !closing && name == "style" {
            if html[open + 1..end].contains('<') {
                scan.sticky = true;
            }
            if self_closing && scan.foreign() {
                empty.push(open..end);
                continue;
            }
            let (close, end) = raw_end(html, end, &STYLE_END);
            sheets.push(StyleBlock {
                open,
                css: from..close,
                end,
                foreign: scan.foreign(),
            });
            from = end;
            continue;
        }
        if !closing && !scan.foreign() {
            let close = match name.as_str() {
                "textarea" => Some(&*TEXTAREA_END),
                "title" => Some(&*TITLE_END),
                "xmp" => Some(&*XMP_END),
                "noembed" => Some(&*NOEMBED_END),
                "noframes" => Some(&*NOFRAMES_END),
                "noscript" => Some(&*NOSCRIPT_END),
                "plaintext" => break,
                _ => None,
            };
            if let Some(close) = close {
                from = raw_end(html, end, close).1;
            }
        }
        scan.tag(&name, closing, self_closing);
    }
    (sheets, empty)
}

#[cfg(test)]
pub(in super::super) fn foreign_style_blocks(html: &str) -> Vec<bool> {
    style_blocks(html)
        .into_iter()
        .map(|block| block.foreign)
        .collect()
}

/// Remove blocked elements, comments and doctypes as markup. Quoted attributes
/// and retained raw-text elements are outside this scan.
pub(super) fn strip_blocked_elements(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut scan = ForeignScan::default();
    let mut out = String::with_capacity(html.len());
    let mut copied = 0;
    let mut from = 0;

    while let Some(offset) = html[from..].find('<') {
        let open = from + offset;
        from = open + 1;
        let next = bytes.get(from);
        let closing = next == Some(&b'/');
        let name_start = from + usize::from(closing);
        if !bytes.get(name_start).is_some_and(u8::is_ascii_alphabetic) {
            let declaration = if html[from..].starts_with("!--") {
                HTML_COMMENT.find(&html[open..])
            } else if bytes
                .get(from..from + 8)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"!doctype"))
            {
                DOCTYPE.find(&html[open..])
            } else {
                None
            };
            if let Some(declaration) = declaration {
                from = open + declaration.end();
                out.push_str(&html[copied..open]);
                copied = from;
            } else if matches!(next, Some(b'!' | b'?')) || closing {
                from = html[from..]
                    .find('>')
                    .map_or(html.len(), |offset| from + offset + 1);
            }
            continue;
        }
        let name_end = bytes[name_start..]
            .iter()
            .position(|b| tag_space(*b) || matches!(b, b'/' | b'>'))
            .map_or(bytes.len(), |n| name_start + n);
        let name = html[name_start..name_end].to_ascii_lowercase();
        let blocked_raw = match name.as_str() {
            "script" => Some(&*SCRIPT_END),
            "noscript" => Some(&*NOSCRIPT_END),
            "iframe" => Some(&*IFRAME_END),
            "noembed" => Some(&*NOEMBED_END),
            "noframes" => Some(&*NOFRAMES_END),
            _ => None,
        };
        let blocked = blocked_raw.is_some()
            || matches!(
                name.as_str(),
                "link"
                    | "frame"
                    | "frameset"
                    | "fencedframe"
                    | "marquee"
                    | "object"
                    | "embed"
                    | "applet"
                    | "base"
                    | "meta"
                    | "portal"
                    | "animatetransform"
                    | "animatemotion"
                    | "animate"
                    | "set"
            );
        let (end, self_closing) = tag_end(bytes, name_end).unwrap_or((html.len(), false));
        // Only Studio's own forged `<meta>`/`<style>` preamble shells are dropped for a
        // reserved marker, and only on start tags: browsers ignore end-tag attributes, so
        // an end tag is never judged by them. The same attributes on any other start tag
        // are stripped by the attribute pass instead of dropping the element.
        let reserved_pandacode_attr = !closing
            && matches!(name.as_str(), "meta" | "style")
            && scan_tag(html, open).1.iter().any(|attr| {
                let attr_name = html[attr.name.clone()].to_ascii_lowercase();
                matches!(
                    attr_name.as_str(),
                    "data-pandacode-tokens"
                        | "data-pandacode-policy"
                        | "data-pandacode-viewport"
                        | "data-pandacode-color-scheme"
                )
            });
        from = end;
        if !(closing || (scan.foreign() && self_closing)) {
            let raw = blocked_raw.or(match name.as_str() {
                "style" => Some(&*STYLE_END),
                "textarea" if !scan.foreign() => Some(&*TEXTAREA_END),
                "title" if !scan.foreign() => Some(&*TITLE_END),
                "xmp" if !scan.foreign() => Some(&*XMP_END),
                _ => None,
            });
            if let Some(raw) = raw {
                from = raw_end(html, end, raw).1;
            } else if name == "plaintext" && !scan.foreign() {
                break;
            }
        }
        if blocked || reserved_pandacode_attr {
            out.push_str(&html[copied..open]);
            copied = from;
        } else {
            scan.tag(&name, closing, self_closing);
        }
    }
    out.push_str(&html[copied..]);
    out
}

/// One sanitizer pass. Removals come before the URL filters, so text a removal joins
/// (`u<!---->rl(`, `u\rl(`) is still filtered; `sanitize_artboard` repeats until stable.
#[cfg(test)]
pub(in super::super) fn sanitize_pass(html: &str) -> String {
    sanitize_pass_for_viewport(html, None)
}

pub(super) fn sanitize_pass_for_viewport(html: &str, viewport: Option<u32>) -> String {
    let html = close_foreign_empty_styles(&strip_blocked_elements(html));
    // A foreign style element can tokenize apparent CSS as markup. When one of
    // its apparent tags swallows the close we found, the remainder has no trusted
    // boundary. Discard it before any stylesheet or attribute can be re-emitted.
    let end = style_blocks(&html)
        .iter()
        .find(|block| block.foreign && foreign_style_close_is_ambiguous(&html, block))
        .map_or(html.len(), |block| block.open);
    let html = &html[..end];
    let html = map_style_blocks(html, |block| {
        let whole = &html[block.open..block.end];
        let raw_css = &html[block.css.clone()];
        // HTML style is raw text. SVG/MathML style parses markup and character references:
        // drop the whole element if it contains character references or any `<` in its body.
        if block.foreign && (CHAR_REF.is_match(whole) || raw_css.contains('<')) {
            return String::new();
        }
        let cleaned = preview_css(raw_css, viewport);
        if block.foreign && (CHAR_REF.is_match(&cleaned) || cleaned.contains('<')) {
            return String::new();
        }
        format!(
            "{}{}{}",
            &html[block.open..block.css.start],
            cleaned,
            &html[block.css.end..block.end],
        )
    });
    map_tag_attrs(&html, |tag, name, separator, value| {
        sanitize_attr(tag, name, separator, value, viewport)
    })
}

pub(super) fn foreign_style_close_is_ambiguous(html: &str, block: &StyleBlock) -> bool {
    static TAG_START: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| pattern(r"<[a-zA-Z-][^<>/\t\n\x0c\r ]*[>/\t\n\x0c\r ]"));
    let css = &html[block.css.clone()];
    let mut consumed = block.css.start;
    for candidate in TAG_START.find_iter(css) {
        if block.css.start + candidate.start() < consumed {
            continue;
        }
        let name_end = block.css.start + candidate.end() - 1;
        match tag_end(html.as_bytes(), name_end) {
            Some((end, _)) if end <= block.end => consumed = end,
            _ => return true,
        }
    }
    false
}

pub(super) fn map_style_blocks(html: &str, mut map: impl FnMut(&StyleBlock) -> String) -> String {
    let mut output = String::with_capacity(html.len());
    let mut copied = 0;
    for block in style_blocks(html) {
        output.push_str(&html[copied..block.open]);
        output.push_str(&map(&block));
        copied = block.end;
    }
    output.push_str(&html[copied..]);
    output
}

/// Resolve CSS escapes and remove tag-shaped markup outside strings and comments.
pub(in super::super) fn strip_css_escapes_and_markup(css: &str) -> String {
    CSS_NORMALIZE
        .replace_all(css, |syntax: &regex::Captures| {
            if let Some(literal) = syntax.name("literal") {
                literal.as_str().to_owned()
            } else if let Some(escape) = syntax.name("escape") {
                // An escaped quote, backslash or comment delimiter outside a string is
                // part of a CSS identifier. Keep it escaped with six hex digits (matching
                // Studio/Benchmark) so it never opens a string or comment hiding a loader.
                let decoded = decode_css_escapes(escape.as_str());
                let mut safe = String::with_capacity(decoded.len());
                for ch in decoded.chars() {
                    if matches!(ch, '\\' | '"' | '\'' | '/' | '*') {
                        use std::fmt::Write;
                        let _ = write!(safe, "\\{:06x} ", ch as u32);
                    } else {
                        safe.push(ch);
                    }
                }
                safe
            } else {
                String::new()
            }
        })
        .into_owned()
}

/// `@import`, non-`data:` `url(...)` and bare-string loaders (`image-set("a.png")`) removed.
pub(in super::super) fn filter_css_loaders(text: &str) -> String {
    filter_css_urls(text, safe_preview_url)
}

pub(super) fn filter_css_urls(text: &str, mut keep: impl FnMut(&str, bool) -> bool) -> String {
    CSS_RESOURCES
        .replace_all(text, |caps: &regex::Captures| {
            if caps.name("literal").is_some() {
                caps[0].to_owned()
            } else if caps.name("import").is_some() {
                String::new()
            } else if let Some(url) = caps.name("url") {
                if &caps["close"] == ")" && keep(url.as_str(), true) {
                    caps[0].to_owned()
                } else {
                    " none".to_owned()
                }
            } else {
                // The leading space stops a CSS replacement becoming an HTML tag name.
                " none(".to_owned()
            }
        })
        .into_owned()
}
