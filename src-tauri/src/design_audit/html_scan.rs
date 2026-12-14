//! The linear, offset-preserving HTML scanner behind the audit, tree and patch tools.
use super::*;

#[derive(Debug)]
pub(in super::super) struct Element {
    pub tag: String,
    pub attrs: String,
    pub start: usize,
    pub open_end: usize,
    pub close_start: usize,
    pub end: usize,
    pub depth: usize,
    /// In SVG/MathML or beneath a foreign ancestor, including HTML integration children.
    pub foreign: bool,
}

#[derive(Debug)]
pub(in super::super) struct HtmlScan {
    pub elements: Vec<Element>,
    /// Byte offsets of `</style>` for real closed HTML `<style>` elements (outside comments,
    /// raw-text elements, and SVG/MathML foreign content).
    pub html_style_close_starts: Vec<usize>,
    /// Byte offset of the first real HTML `</head>` tag (outside comments, raw-text, and foreign content).
    pub first_head_close: Option<usize>,
    /// Byte offset immediately after the last real HTML `<!doctype ...>` or `<html ...>` tag.
    pub last_preamble_end: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HtmlNamespace {
    Html,
    Svg,
    MathMl,
}

pub(super) struct OpenElement {
    pub(super) node_index: usize,
    pub(super) ns: HtmlNamespace,
    pub(super) html_integration: bool,
    pub(super) mathml_text_integration: bool,
}

pub(super) fn html_tag_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// The end of a tag whose name ends at `from`, following the HTML tokenizer's attribute states,
/// and whether it is self-closing; `None` when the text ends before `>`.
pub(super) fn html_tag_end(bytes: &[u8], from: usize) -> Option<(usize, bool)> {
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
    let mut state = State::BeforeName;
    let mut at = from;
    while let Some(&b) = bytes.get(at) {
        at += 1;
        state = match (state, b) {
            (State::Quoted(q), _) if b == q => State::AfterQuoted,
            (State::Quoted(q), _) => State::Quoted(q),
            (State::SelfClosing, b'>') => return Some((at, true)),
            (_, b'>') => return Some((at, false)),
            (State::Unquoted, _) if html_tag_space(b) => State::BeforeName,
            (State::Unquoted, _) => State::Unquoted,
            (State::BeforeValue, b'"' | b'\'') => State::Quoted(b),
            (State::BeforeValue, _) if html_tag_space(b) => State::BeforeValue,
            (State::BeforeValue, _) => State::Unquoted,
            (State::Name | State::AfterName, b'=') => State::BeforeValue,
            (State::Name | State::AfterName, _) if html_tag_space(b) => State::AfterName,
            (State::BeforeName | State::AfterQuoted | State::SelfClosing, _)
                if html_tag_space(b) =>
            {
                State::BeforeName
            }
            (_, b'/') => State::SelfClosing,
            (State::BeforeName | State::SelfClosing, b'=') => State::Name,
            _ => State::Name,
        };
    }
    None
}

pub(super) fn find_html_comment_end(bytes: &[u8], open: usize) -> usize {
    if bytes.get(open + 4) == Some(&b'>') {
        return open + 5;
    }
    if bytes.get(open + 4..open + 6) == Some(b"->") {
        return open + 6;
    }
    let mut i = open + 4;
    while i + 2 < bytes.len() {
        if bytes[i] == b'-' && bytes[i + 1] == b'-' {
            if bytes[i + 2] == b'>' {
                return i + 3;
            }
            if bytes[i + 2] == b'!' && bytes.get(i + 3) == Some(&b'>') {
                return i + 4;
            }
        }
        i += 1;
    }
    bytes.len()
}

pub(super) fn find_raw_text_close(html: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let bytes = html.as_bytes();
    let tag_bytes = tag.as_bytes();
    let mut cursor = from;
    while let Some(rel) = html[cursor..].find("</") {
        let close_start = cursor + rel;
        let name_start = close_start + 2;
        let name_end = name_start + tag_bytes.len();
        if bytes
            .get(name_start..name_end)
            .is_some_and(|slice| slice.eq_ignore_ascii_case(tag_bytes))
        {
            match bytes.get(name_end).copied() {
                Some(b'>') => return Some((close_start, name_end + 1)),
                Some(b) if html_tag_space(b) || b == b'/' => {
                    return html_tag_end(bytes, name_end).map(|(end, _)| (close_start, end));
                }
                _ => {}
            }
        }
        cursor = name_start;
    }
    None
}

pub(super) fn is_foreign_breakout_tag(tag: &str, attrs: &str) -> bool {
    matches!(
        tag,
        "b" | "big"
            | "blockquote"
            | "body"
            | "br"
            | "center"
            | "code"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "embed"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "hr"
            | "i"
            | "img"
            | "li"
            | "listing"
            | "menu"
            | "meta"
            | "nobr"
            | "ol"
            | "p"
            | "pre"
            | "ruby"
            | "s"
            | "small"
            | "span"
            | "strong"
            | "strike"
            | "sub"
            | "sup"
            | "table"
            | "tt"
            | "u"
            | "ul"
            | "var"
    ) || (tag == "font"
        && (attr(attrs, "color").is_some()
            || attr(attrs, "face").is_some()
            || attr(attrs, "size").is_some()))
}

/// Linear single-pass HTML scanner preserving exact source byte offsets while skipping comments,
/// HTML raw-text/RCDATA/plaintext elements, and `<![CDATA[...]]>` spans inside foreign content
/// (`<svg>`/`<math>`), honoring self-closing foreign tags and HTML/MathML integration points.
pub(in super::super) fn scan_html(html: &str) -> HtmlScan {
    const VOID_HTML_TAGS: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    const RAW_HTML_TAGS: &[&str] = &[
        "script", "style", "textarea", "title", "noscript", "iframe", "noembed", "noframes", "xmp",
    ];

    let bytes = html.as_bytes();
    let mut nodes: Vec<Element> = Vec::new();
    let mut stack: Vec<OpenElement> = Vec::new();
    let mut open_tags: HashMap<String, Vec<usize>> = Default::default();
    let mut foreign_depth = 0usize;
    let mut html_style_close_starts = Vec::new();
    let mut first_head_close = None;
    let mut last_preamble_end = None;
    let mut pos = 0usize;

    while pos < bytes.len() {
        let Some(rel) = bytes[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let open = pos + rel;
        let in_foreign_node = stack.last().is_some_and(|f| f.ns != HtmlNamespace::Html);

        // HTML comment: <!-- ... --> or <!-- ... --!> (plus short <!--> / <!--->)
        if bytes[open..].starts_with(b"<!--") {
            pos = find_html_comment_end(bytes, open);
            continue;
        }
        // Foreign-content CDATA section: <![CDATA[ ... ]]> (case-sensitive per HTML5)
        if in_foreign_node && bytes[open..].starts_with(b"<![CDATA[") {
            let after_prefix = open + 9;
            pos = html[after_prefix..]
                .find("]]>")
                .map_or(bytes.len(), |end_rel| after_prefix + end_rel + 3);
            continue;
        }
        // DOCTYPE declaration
        if bytes
            .get(open..open + 9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"<!doctype"))
            && bytes
                .get(open + 9)
                .is_none_or(|&b| html_tag_space(b) || b == b'>')
        {
            let end = bytes[open + 2..]
                .iter()
                .position(|&b| b == b'>')
                .map_or(bytes.len(), |r| open + 2 + r + 1);
            if foreign_depth == 0 {
                last_preamble_end = Some(end);
            }
            pos = end;
            continue;
        }
        // Bogus comments / processing instructions (<!..., <?...)
        if matches!(bytes.get(open + 1), Some(b'!' | b'?')) {
            pos = bytes[open + 2..]
                .iter()
                .position(|&b| b == b'>')
                .map_or(bytes.len(), |r| open + 2 + r + 1);
            continue;
        }
        // Closing tag </name ...>
        if bytes.get(open + 1) == Some(&b'/') {
            match bytes.get(open + 2).copied() {
                Some(b) if b.is_ascii_alphabetic() => {
                    let name_start = open + 2;
                    let name_end = bytes[name_start..]
                        .iter()
                        .position(|&b| html_tag_space(b) || matches!(b, b'/' | b'>'))
                        .map_or(bytes.len(), |r| name_start + r);
                    let Some((end, _)) = html_tag_end(bytes, name_end) else {
                        break;
                    };
                    let tag = html[name_start..name_end].to_ascii_lowercase();
                    if tag == "head" && foreign_depth == 0 && first_head_close.is_none() {
                        first_head_close = Some(open);
                    }
                    if let Some(at) = open_tags
                        .get(&tag)
                        .and_then(|positions| positions.last())
                        .copied()
                    {
                        let index = stack[at].node_index;
                        nodes[index].close_start = open;
                        nodes[index].end = end;
                        // Each opening tag is pushed and removed at most once, even
                        // when a mismatched close unwinds many unclosed descendants.
                        while stack.len() > at {
                            let frame = stack.pop().unwrap();
                            if frame.ns != HtmlNamespace::Html {
                                foreign_depth -= 1;
                            }
                            let positions =
                                open_tags.get_mut(&nodes[frame.node_index].tag).unwrap();
                            positions.pop();
                        }
                    }
                    pos = end;
                    continue;
                }
                Some(b'>') => {
                    pos = open + 3;
                    continue;
                }
                _ => {
                    pos = bytes[open + 2..]
                        .iter()
                        .position(|&b| b == b'>')
                        .map_or(bytes.len(), |r| open + 2 + r + 1);
                    continue;
                }
            }
        }
        // Opening tag <name ...>
        if !bytes.get(open + 1).is_some_and(u8::is_ascii_alphabetic) {
            pos = open + 1;
            continue;
        }
        let name_start = open + 1;
        let name_end = bytes[name_start..]
            .iter()
            .position(|&b| html_tag_space(b) || matches!(b, b'/' | b'>'))
            .map_or(bytes.len(), |r| name_start + r);
        let Some((end, self_closing)) = html_tag_end(bytes, name_end) else {
            break;
        };
        let tag = html[name_start..name_end].to_ascii_lowercase();
        let attrs = &html[name_end..end - 1];

        let mut insertion_ns = match stack.last() {
            None => HtmlNamespace::Html,
            Some(top) if top.ns == HtmlNamespace::Html || top.html_integration => {
                HtmlNamespace::Html
            }
            Some(top)
                if top.mathml_text_integration
                    && !matches!(tag.as_str(), "mglyph" | "malignmark") =>
            {
                HtmlNamespace::Html
            }
            Some(top) => top.ns,
        };

        // HTML5 foreign-content breakout tags pop foreign elements back to HTML or an integration point.
        if insertion_ns != HtmlNamespace::Html && is_foreign_breakout_tag(&tag, attrs) {
            while let Some(top) = stack.last() {
                if top.ns == HtmlNamespace::Html
                    || top.html_integration
                    || top.mathml_text_integration
                {
                    break;
                }
                let frame = stack.pop().unwrap();
                if frame.ns != HtmlNamespace::Html {
                    foreign_depth -= 1;
                }
                let positions = open_tags.get_mut(&nodes[frame.node_index].tag).unwrap();
                positions.pop();
            }
            insertion_ns = HtmlNamespace::Html;
        }

        let element_ns = if insertion_ns == HtmlNamespace::Html {
            match tag.as_str() {
                "svg" => HtmlNamespace::Svg,
                "math" => HtmlNamespace::MathMl,
                _ => HtmlNamespace::Html,
            }
        } else {
            insertion_ns
        };

        // HTML raw-text, RCDATA and plaintext elements cannot invent HTML elements inside.
        if element_ns == HtmlNamespace::Html {
            if tag == "plaintext" {
                break;
            }
            if RAW_HTML_TAGS.contains(&tag.as_str()) {
                if let Some((close_start, close_end)) = find_raw_text_close(html, end, &tag) {
                    if tag == "style" && foreign_depth == 0 {
                        html_style_close_starts.push(close_start);
                    }
                    pos = close_end;
                    continue;
                }
                break;
            }
        }

        if tag == "html" && element_ns == HtmlNamespace::Html && foreign_depth == 0 {
            last_preamble_end = Some(end);
        }

        let void = match element_ns {
            HtmlNamespace::Html => VOID_HTML_TAGS.contains(&tag.as_str()),
            HtmlNamespace::Svg | HtmlNamespace::MathMl => self_closing,
        };
        let node_index = nodes.len();
        let html_integration = (element_ns == HtmlNamespace::Svg
            && matches!(tag.as_str(), "foreignobject" | "desc" | "title"))
            || (element_ns == HtmlNamespace::MathMl
                && tag == "annotation-xml"
                && attr(attrs, "encoding").is_some_and(|enc| {
                    enc.eq_ignore_ascii_case("text/html")
                        || enc.eq_ignore_ascii_case("application/xhtml+xml")
                }));
        let mathml_text_integration = element_ns == HtmlNamespace::MathMl
            && matches!(tag.as_str(), "mi" | "mo" | "mn" | "ms" | "mtext");
        nodes.push(Element {
            tag,
            attrs: attrs.into(),
            start: open,
            open_end: end,
            close_start: end,
            end,
            depth: stack.len(),
            foreign: foreign_depth > 0 || element_ns != HtmlNamespace::Html,
        });
        if !void {
            open_tags
                .entry(nodes[node_index].tag.clone())
                .or_default()
                .push(stack.len());
            if element_ns != HtmlNamespace::Html {
                foreign_depth += 1;
            }
            stack.push(OpenElement {
                node_index,
                ns: element_ns,
                html_integration,
                mathml_text_integration,
            });
        }
        pos = end;
    }

    HtmlScan {
        elements: nodes,
        html_style_close_starts,
        first_head_close,
        last_preamble_end,
    }
}

/// Source offsets remain intact; comments, raw-text content and foreign CDATA cannot invent elements.
pub(in super::super) fn elements(html: &str) -> Vec<Element> {
    scan_html(html).elements
}
