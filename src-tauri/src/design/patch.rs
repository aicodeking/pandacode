//! Surgical artboard patches and audit summaries.
use serde::Deserialize;
use serde_json::{json, Value};
use super::{audit, screenshot, MAX_PATCHED_ARTBOARD, PATCH_TOO_LARGE, Result};
use super::system::DesignTokens;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchOperation {
    pub action: String,
    pub find: Option<String>,
    pub selector: Option<String>,
    pub value: String,
    #[serde(default, rename = "replaceAll")]
    pub replace_all: bool,
}
/// Elements whose content the parser reads as raw text (or escapable raw text): escaped
/// text would show its entities literally (`&amp;` in a title) or break the CSS or script.
const RAW_TEXT_TAGS: &[&str] = &[
    "style",
    "script",
    "title",
    "textarea",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
];
pub(super) const RAW_TEXT_REFUSAL: &str = "set_text cannot change a <style>, <script>, <title>, \
     <textarea> or other raw-text element. Use append_css to add CSS, or replace with a find \
     string for other raw text.";
pub(super) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
pub(super) fn matches_selector(node: &audit::Element, selector: &str) -> bool {
    if let Some(id) = selector.strip_prefix('#') {
        return audit::attr(&node.attrs, "id").is_some_and(|v| v == id);
    }
    if let Some(class) = selector.strip_prefix('.') {
        return audit::attr(&node.attrs, "class")
            .is_some_and(|v| v.split_whitespace().any(|c| c == class));
    }
    node.tag.eq_ignore_ascii_case(selector)
}
pub fn patch_html(html: &str, operations: Vec<PatchOperation>) -> Result<String> {
    if operations.is_empty() || operations.len() > 50 {
        return Err("Supply 1–50 patch operations.".into());
    }
    let mut html = html.to_owned();
    for op in operations {
        if op.value.contains('\0') {
            return Err("Patch value must be text.".into());
        }
        match op.action.as_str() {
            "replace" => {
                let find = op
                    .find
                    .filter(|v| !v.is_empty())
                    .ok_or("replace requires a nonempty find string.")?;
                let matches = html.matches(&find).count();
                if matches == 0 {
                    return Err("Patch find string was not found.".into());
                }
                if !op.replace_all && matches > 1 {
                    return Err(
                        "Ambiguous patch: find must match exactly once, or set replaceAll: true."
                            .into(),
                    );
                }
                let count = if op.replace_all { matches } else { 1 };
                let patched_len = find
                    .len()
                    .checked_mul(count)
                    .and_then(|removed| html.len().checked_sub(removed))
                    .and_then(|remaining| {
                        op.value
                            .len()
                            .checked_mul(count)
                            .and_then(|added| remaining.checked_add(added))
                    })
                    .filter(|length| *length <= MAX_PATCHED_ARTBOARD);
                if patched_len.is_none() {
                    return Err(PATCH_TOO_LARGE.into());
                }
                html = if op.replace_all {
                    html.replace(&find, &op.value)
                } else {
                    html.replacen(&find, &op.value, 1)
                };
            }
            "append_css" => {
                if op.value.to_ascii_lowercase().contains("</style") {
                    return Err("CSS cannot close its style element.".into());
                }
                let scan = audit::scan_html(&html);
                if let Some(&pos) = scan.html_style_close_starts.last() {
                    html.insert_str(pos, &op.value);
                } else {
                    let pos = scan
                        .first_head_close
                        .or(scan.last_preamble_end)
                        .unwrap_or(0);
                    html.insert_str(pos, &format!("<style>{}</style>", op.value));
                }
            }
            "set_text" | "set_style" => {
                let selector = op
                    .selector
                    .filter(|s| !s.is_empty())
                    .ok_or("A selector is required.")?;
                let bare = selector.trim_start_matches(['#', '.']);
                if bare.is_empty()
                    || !bare
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                {
                    return Err("Use a simple #id, .class or tag selector.".into());
                }
                let raw_text = |tag: &str| {
                    RAW_TEXT_TAGS
                        .iter()
                        .any(|raw| tag.eq_ignore_ascii_case(raw))
                };
                if op.action == "set_text" && raw_text(&selector) {
                    return Err(RAW_TEXT_REFUSAL.into());
                }
                let nodes = audit::elements(&html);
                let matched: Vec<_> = nodes
                    .iter()
                    .filter(|n| matches_selector(n, &selector))
                    .collect();
                if matched.is_empty() && op.action == "set_text" {
                    // HTML raw-text elements are never matched: their content is not markup.
                    return Err(format!(
                        "Selector matched no element; prefer an id. {RAW_TEXT_REFUSAL}"
                    ));
                }
                if matched.len() != 1 {
                    return Err("Selector must match exactly one element; prefer an id.".into());
                }
                let node = matched[0];
                if op.action == "set_text" {
                    // SVG's own <style>, <script> and <title> are matched; refuse them alike.
                    if raw_text(&node.tag) {
                        return Err(RAW_TEXT_REFUSAL.into());
                    }
                    if node.close_start == node.open_end && node.end == node.open_end {
                        return Err("set_text requires a closed, non-void element.".into());
                    }
                    html.replace_range(node.open_end..node.close_start, &escape_html(&op.value));
                } else {
                    let style = audit::merge_style(
                        &screenshot::decode_char_refs(
                            &audit::attr(&node.attrs, "style").unwrap_or_default(),
                        ),
                        &op.value,
                    )?;
                    let original = &html[node.start..node.open_end];
                    let mut opening = original.to_owned();
                    let attr_offset = 1 + node.tag.len();
                    for range in audit::attribute_ranges(&node.attrs, "style")
                        .into_iter()
                        .rev()
                    {
                        opening
                            .replace_range(attr_offset + range.start..attr_offset + range.end, "");
                    }
                    let pos = opening.len()
                        - if self_closing(&opening, attr_offset) { 2 } else { 1 };
                    opening.insert_str(pos, &format!(" style=\"{}\"", escape_html(&style)));
                    html.replace_range(node.start..node.open_end, &opening);
                }
            }
            _ => return Err("Unknown patch action.".into()),
        }
        if html.len() > MAX_PATCHED_ARTBOARD {
            return Err(PATCH_TOO_LARGE.into());
        }
    }
    Ok(html)
}

/// Whether the opening tag `opening` (`<tag ...>`, attributes from byte `from`) ends with a
/// self-closing `/>`, read the way the HTML tokenizer does: a `/` inside an unquoted
/// attribute value (`href=/docs/>`) belongs to the value, so that tag is not self-closing.
fn self_closing(opening: &str, from: usize) -> bool {
    let bytes = opening.as_bytes();
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c');
    let mut i = from.min(bytes.len());
    loop {
        while i < bytes.len() && space(bytes[i]) {
            i += 1;
        }
        match bytes.get(i) {
            None | Some(b'>') => return false,
            Some(b'/') => {
                if bytes.get(i + 1) == Some(&b'>') {
                    return true;
                }
                i += 1;
                continue;
            }
            Some(_) => {}
        }
        // Attribute name: the first character may be anything (even `=`).
        i += 1;
        while i < bytes.len() && !space(bytes[i]) && !matches!(bytes[i], b'/' | b'>' | b'=') {
            i += 1;
        }
        while i < bytes.len() && space(bytes[i]) {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            continue;
        }
        i += 1;
        while i < bytes.len() && space(bytes[i]) {
            i += 1;
        }
        match bytes.get(i) {
            Some(&quote) if quote == b'"' || quote == b'\'' => {
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                i += 1;
            }
            // Unquoted: everything up to whitespace or `>`, slashes included.
            _ => {
                while i < bytes.len() && !space(bytes[i]) && bytes[i] != b'>' {
                    i += 1;
                }
            }
        }
    }
}

pub(super) fn audit_summary(name: &str, html: &str, tokens: &DesignTokens) -> Value {
    let report = audit::audit(name, html, tokens);
    json!({"score":report.score,"tokenAdherence":report.token_adherence,"hardcodedColors":report.hardcoded_colors.len(),"contrastIssues":report.contrast_issues.len(),"warnings":report.warnings})
}

#[test]
fn patch_selector_ignores_raw_text_duplicates() {
    for tag in [
        "noscript",
        "iframe",
        "noembed",
        "noframes",
        "xmp",
        "plaintext",
    ] {
        let html =
            format!("<main id=unique>Visible</main><{tag}><main id=unique>Raw</main></{tag}>");
        let patched = patch_html(
            &html,
            vec![PatchOperation {
                action: "set_text".into(),
                find: None,
                selector: Some("#unique".into()),
                value: "Updated".into(),
                replace_all: false,
            }],
        )
        .unwrap();
        assert_eq!(patched, html.replacen("Visible", "Updated", 1), "{tag}");
    }
}

#[test]
fn patch_selector_ignores_svg_cdata_and_rejects_cdata_only_match() {
    let both = r#"<svg><![CDATA[<h1 id="hero">fake</h1>]]></svg><h1 id="hero">real</h1>"#;
    let patched_text = patch_html(
        both,
        vec![PatchOperation {
            action: "set_text".into(),
            find: None,
            selector: Some("#hero".into()),
            value: "Updated".into(),
            replace_all: false,
        }],
    )
    .unwrap();
    assert_eq!(
        patched_text,
        r#"<svg><![CDATA[<h1 id="hero">fake</h1>]]></svg><h1 id="hero">Updated</h1>"#
    );

    let patched_style = patch_html(
        both,
        vec![PatchOperation {
            action: "set_style".into(),
            find: None,
            selector: Some("#hero".into()),
            value: "color: var(--color-text)".into(),
            replace_all: false,
        }],
    )
    .unwrap();
    assert_eq!(
        patched_style,
        r#"<svg><![CDATA[<h1 id="hero">fake</h1>]]></svg><h1 id="hero" style="color:var(--color-text)">real</h1>"#
    );

    let cdata_only = r#"<svg><![CDATA[<h1 id="hero">fake</h1>]]></svg>"#;
    for action in ["set_text", "set_style"] {
        assert!(
            patch_html(
                cdata_only,
                vec![PatchOperation {
                    action: action.into(),
                    find: None,
                    selector: Some("#hero".into()),
                    value: "color:red".into(),
                    replace_all: false,
                }],
            )
            .is_err(),
            "{action} must not match pseudo-elements inside SVG CDATA"
        );
    }
}

#[test]
fn append_css_ignores_comments_raw_text_and_foreign_cdata() {
    let append = |html: &str, css: &str| {
        patch_html(
            html,
            vec![PatchOperation {
                action: "append_css".into(),
                find: None,
                selector: None,
                value: css.into(),
                replace_all: false,
            }],
        )
        .unwrap()
    };

    assert_eq!(
        append(
            "<style>h1{color:red}</style><!-- </style> -->",
            "p{margin:0}"
        ),
        "<style>h1{color:red}p{margin:0}</style><!-- </style> -->"
    );
    assert_eq!(
        append(
            "<style>h1{color:red}</style><textarea></style></textarea>",
            "p{margin:0}"
        ),
        "<style>h1{color:red}p{margin:0}</style><textarea></style></textarea>"
    );
    assert_eq!(
        append(
            "<style>h1{color:red}</style><svg><![CDATA[</style>]]></svg>",
            "p{margin:0}"
        ),
        "<style>h1{color:red}p{margin:0}</style><svg><![CDATA[</style>]]></svg>"
    );
    assert_eq!(
        append(
            "<style>h1{color:red}</style><svg><style>.icon{fill:blue}</style></svg>",
            "p{margin:0}"
        ),
        "<style>h1{color:red}p{margin:0}</style><svg><style>.icon{fill:blue}</style></svg>"
    );
    assert_eq!(
        append(
            "<!doctype html><html><head><!-- </head> --></head><body><!-- </style> --><textarea></style></textarea></body></html>",
            "p{margin:0}"
        ),
        "<!doctype html><html><head><!-- </head> --><style>p{margin:0}</style></head><body><!-- </style> --><textarea></style></textarea></body></html>"
    );
    assert_eq!(
        append("<main>Hi</main><!-- </style> -->", "p{margin:0}"),
        "<style>p{margin:0}</style><main>Hi</main><!-- </style> -->"
    );
    assert_eq!(
        append(
            "<textarea></style></textarea><main>Hi</main>",
            "p{margin:0}"
        ),
        "<style>p{margin:0}</style><textarea></style></textarea><main>Hi</main>"
    );
}

#[test]
fn set_text_refuses_raw_text_elements() {
    let set_text = |html: &str, selector: &str| {
        patch_html(
            html,
            vec![PatchOperation {
                action: "set_text".into(),
                find: None,
                selector: Some(selector.into()),
                value: "a > b & \"c\"".into(),
                replace_all: false,
            }],
        )
    };
    // By tag, and SVG's own raw-text-like elements, which the scanner does match.
    for (html, selector) in [
        ("<style>h1{color:red}</style>", "style"),
        ("<SCRIPT>let a = 1;</SCRIPT>", "SCRIPT"),
        ("<head><title>Home</title></head>", "title"),
        ("<textarea>Hi</textarea>", "textarea"),
        ("<svg><style id=s>.a{fill:red}</style></svg>", "#s"),
        ("<svg><title id=t>Icon</title></svg>", "#t"),
    ] {
        assert_eq!(
            set_text(html, selector).unwrap_err(),
            RAW_TEXT_REFUSAL,
            "{html}"
        );
    }
    // By id or class: HTML raw-text elements are never matched, and the error says why.
    for (html, selector) in [
        ("<style id=s>h1{color:red}</style>", "#s"),
        ("<textarea class=t>Hi</textarea>", ".t"),
    ] {
        let error = set_text(html, selector).unwrap_err();
        assert!(error.ends_with(RAW_TEXT_REFUSAL), "{error}");
    }
    // Ordinary elements still take escaped text.
    assert_eq!(
        set_text("<h1 id=t>Old</h1>", "#t").unwrap(),
        "<h1 id=t>a &gt; b &amp; &quot;c&quot;</h1>"
    );
}

#[cfg(test)]
fn set_style(html: &str, selector: &str) -> String {
    patch_html(
        html,
        vec![PatchOperation {
            action: "set_style".into(),
            find: None,
            selector: Some(selector.into()),
            value: "color: red".into(),
            replace_all: false,
        }],
    )
    .unwrap()
}

#[test]
fn set_style_keeps_unquoted_values_ending_in_a_slash() {
    assert_eq!(
        set_style("<a id=x href=/docs/>Docs</a>", "#x"),
        r#"<a id=x href=/docs/ style="color:red">Docs</a>"#
    );
    assert_eq!(
        set_style("<a id=x href=/docs/ >Docs</a>", "#x"),
        r#"<a id=x href=/docs/  style="color:red">Docs</a>"#
    );
}

#[test]
fn set_style_keeps_quoted_values_and_marks_real_self_closing_tags() {
    assert_eq!(
        set_style(r#"<a id="x" href="/a/>b/">L</a>"#, "#x"),
        r#"<a id="x" href="/a/>b/" style="color:red">L</a>"#
    );
    assert_eq!(
        set_style(r#"<p><img id="i" src="a.png"/></p>"#, "#i"),
        r#"<p><img id="i" src="a.png" style="color:red"/></p>"#
    );
    assert_eq!(
        set_style("<p><img id=i src=a.png /></p>", "#i"),
        r#"<p><img id=i src=a.png  style="color:red"/></p>"#
    );
    assert_eq!(
        set_style("<p><br id=b></p>", "#b"),
        r#"<p><br id=b style="color:red"></p>"#
    );
}

#[test]
fn self_closing_reads_the_opening_tag_like_html() {
    assert!(!self_closing("<a href=/docs/>", 2));
    assert!(self_closing("<br/>", 3));
    assert!(self_closing("<img src='a/' />", 4));
    assert!(!self_closing("<a title=\"x/>\">", 2));
    assert!(self_closing("<x a b/>", 2));
}


#[test]
fn set_text_ignores_html_self_closing_slash() {
    let html = r#"<div id="card"><div class="icon" /></div>Real body</div>"#;
    let patched = patch_html(html, vec![PatchOperation {
        action: "set_text".into(), find: None, selector: Some("#card".into()),
        value: "Updated".into(), replace_all: false,
    }]).unwrap();
    assert_eq!(patched, r#"<div id="card">Updated</div>"#);
}
