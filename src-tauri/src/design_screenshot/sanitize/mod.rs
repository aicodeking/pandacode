//! Sanitizing artboard markup and CSS into an inert, offline document.
use super::*;
use base64::engine::general_purpose::STANDARD_NO_PAD;

mod urls;
mod tags;
mod blocks;
mod filter_params;
mod css_budget;
#[cfg(test)]
mod tests;
use urls::{preview_url_cost, sanitize_attr, autofocus_attr};
pub(super) use urls::{fragment_attr, quoted_value, style_attr, decode_char_ref};
pub(crate) use urls::{safe_preview_url, decode_char_refs};
pub(super) use tags::{tag_space, scan_tag, decode_css_escapes};
use tags::{scan_tag_with, map_tag_attrs, map_tags, filter_url_attributes};
#[cfg(test)]
pub(super) use tags::sanitize_tag_attrs;
#[cfg(test)]
pub(crate) use tags::neutralise_urls;
use blocks::{sanitize_pass_for_viewport, map_style_blocks, filter_css_urls};
pub(super) use blocks::{
    ForeignScan, style_blocks, strip_css_escapes_and_markup, filter_css_loaders,
};
#[cfg(test)]
pub(super) use blocks::{foreign_style_blocks, sanitize_pass};
pub(super) use filter_params::{
    limit_document_media, FILTER_BLUR_MAX_PX, MAX_FILTER_DECLARATIONS, MAX_FILTER_PRIMITIVES,
    SHADOW_SPREAD_MAX_PX, MAX_SHADOW_LAYERS, FILTER_PRIMITIVES,
};
use filter_params::{
    SHADOW_PROPERTIES, SHADOW_TOKEN_PREFIX, MATH_LENGTH, OPAQUE_VALUE, FILTER_PROPERTIES,
    budget_filter_param,
};
#[cfg(test)]
pub(super) use filter_params::{FILTER_STD_DEVIATION_MAX, FILTER_MORPHOLOGY_RADIUS_MAX, FILTER_DISPLACEMENT_SCALE_MAX, FILTER_NUM_OCTAVES_MAX, FILTER_CONVOLVE_ORDER_MAX, FILTER_SURFACE_SCALE_MAX, FILTER_BASE_FREQUENCY_MAX, FILTER_REGION_MAX_PERCENT, FILTER_REGION_MIN_PERCENT, FILTER_REGION_MAX_USER_SPACE};
#[cfg(test)]
use filter_params::svg_number;
use css_budget::FilterArgs;
pub(super) use css_budget::limit_document_filters;

/// Sanitizer passes before a preview is refused. A pass only removes text, so a document
/// that still changes after this many was built to reassemble what a pass took out.
pub(super) const SANITIZE_PASSES: usize = 8;
/// URL-bearing attributes (matched on the name after any `prefix:`, or on the whole name
/// for `xml:base`, which rebases every relative URL beneath it).
pub(super) const URL_ATTRS: &[&str] = &[
    "src",
    "href",
    "srcset",
    "imagesrcset",
    "srcdoc",
    "attributionsrc",
    "cite",
    "profile",
    "classid",
    "icon",
    "poster",
    "data",
    "action",
    "formaction",
    "background",
    "ping",
    "manifest",
    "codebase",
    "archive",
    "longdesc",
    "usemap",
    "lowsrc",
    "dynsrc",
    "xml:base",
];
const CSS_PRESENTATION_ATTRS: &[&str] = &[
    "cursor",
    "fill",
    "stroke",
    "filter",
    "clip-path",
    "mask",
    "mask-image",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
    "background",
];

fn css_attribute_value(tag: &str, name: &str, raw: &str) -> Option<String> {
    if name != "style" && !CSS_PRESENTATION_ATTRS.contains(&name) {
        return None;
    }
    let value = if raw.starts_with(['"', '\'']) {
        quoted_value(raw)?
    } else {
        raw
    };
    let css = decode_char_refs(value);
    if name == "background" && tag != "svg" {
        // HTML's legacy background attribute holds a URL. Only CSS function
        // syntax can take the CSS path on other elements.
        let function = css.trim_start().split_once('(').is_some_and(|(name, _)| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || matches!(b, b'-' | b'_'))
        });
        if !function
            || matches!(
                tag,
                "body" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
            )
        {
            return None;
        }
    }
    Some(css)
}

pub(super) fn pattern(source: &str) -> regex::Regex {
    regex::Regex::new(source).expect("preview sanitizer pattern")
}

/// HTML comments, including an unterminated one (which runs to the end).
const HTML_COMMENT_MARKUP: &str = r"<!--.*?(?:--!?>|\z)";
pub(super) static HTML_COMMENT: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| pattern(&format!("(?s){HTML_COMMENT_MARKUP}")));
/// Doctypes, quoted identifiers included, and an unterminated one at the end of input.
const DOCTYPE_MARKUP: &str = r#"(?i:<!doctype(?:"[^"]*(?:"|\z)|'[^']*(?:'|\z)|[^'">])*(?:>|\z))"#;
pub(super) static DOCTYPE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| pattern(DOCTYPE_MARKUP));
/// `<style>` elements (raw text in HTML, entity-decoded in foreign content).
#[cfg(test)]
pub(super) static STYLE_BLOCK: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    pattern(
        r#"(?is)(<style(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*)?>)(.*?)(</style(?:[\t\n\x0c\r /][^>]*)?>|\z)"#,
    )
});
/// A CSS string ends at an unescaped newline, even without a closing quote.
const CSS_STRING: &str = r#"(?:"(?:\\(?:[a-fA-F0-9]{1,6}(?:\r\n|[\t\n\x0c\r ])?|\r\n|.)|[^"\\\r\n\x0c])*"?|'(?:\\(?:[a-fA-F0-9]{1,6}(?:\r\n|[\t\n\x0c\r ])?|\r\n|.)|[^'\\\r\n\x0c])*'?)"#;
const CSS_COMMENT: &str = r"/\*.*?(?:\*/|\z)";
/// Tag-shaped markup outside CSS strings can disguise a loader. Range delimiters
/// such as the '<' in (width<600px) have no tag name.
static CSS_NORMALIZE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    pattern(&format!(
        r#"(?s)(?P<literal>{CSS_STRING}|{CSS_COMMENT})|(?P<escape>\\(?:[a-fA-F0-9]{{1,6}}(?:\r\n|[\t\n\x0c\r ])?|\r\n|.)?)|{HTML_COMMENT_MARKUP}|{DOCTYPE_MARKUP}|</?[A-Za-z][A-Za-z0-9:-]*(?:[\t\n\x0c\r /][^>]*)?>"#
    ))
});
/// A character reference, named or numeric, with or without its semicolon.
pub(super) static CHAR_REF: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| pattern(r"&[#a-zA-Z]"));
/// Match loaders only when the scan has not already entered a CSS string or comment.
static CSS_RESOURCES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    pattern(&format!(
        r#"(?is)(?P<literal>{CSS_STRING}|{CSS_COMMENT})|(?P<import>@import\b(?:{CSS_STRING}|[^;<"'])*;?)|url\(\s*(?P<url>"[^"<\r\n\x0c]*"|'[^'<\r\n\x0c]*'|[^)<"']*)\s*(?P<close>\)?)|\b(?:image-set|image|cross-fade|element|src)\("#
    ))
});
/// A URL attribute assignment anywhere in the text (`xlink:href=`, `src =` ...), whatever
/// markup surrounds it: the name and `=`. Scan the value separately so regex
/// capture tracking never runs over a potentially huge inline value.
pub(super) static URL_ASSIGN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    pattern(&format!(
        r"(?i)((?:[a-z0-9_.-]+:)?(?:{}))(\s*=\s*)",
        URL_ATTRS.join("|")
    ))
});

const MAX_DOC_FONT_DECODED_BYTES: usize = 256 * 1024;

/// Decoded CSS from a stylesheet or an inline style. Resource filters are scoped to
/// this CSS, and markup escapes leave range delimiters intact.
pub(super) fn sanitize_css(css: &str) -> String {
    escape_css_markup(&filter_css_loaders(&strip_css_escapes_and_markup(css)))
}

fn preview_css(css: &str, viewport: Option<u32>) -> String {
    let css = sanitize_css(css);
    if viewport.is_none() {
        return css;
    }
    static TOKENS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        pattern(&format!(
            r"(?is){CSS_STRING}|{CSS_COMMENT}|url\([^)]*\)|(?P<length>[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:e[+-]?[0-9]+)?)[sld]?vh|[#\w-]+"
        ))
    });
    TOKENS
        .replace_all(&css, |token: &regex::Captures| {
            let matched = token.get(0).unwrap();
            let identifier =
                |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-') || !ch.is_ascii();
            if let Some(length) = token.name("length") {
                if !css[..matched.start()]
                    .chars()
                    .next_back()
                    .is_some_and(identifier)
                    && !css[matched.end()..].chars().next().is_some_and(identifier)
                {
                    return format!("calc({} * var(--pandacode-vh))", length.as_str());
                }
            }
            matched.as_str().to_owned()
        })
        .into_owned()
}

pub(super) fn escape_css_markup(css: &str) -> String {
    let mut safe = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    while let Some(ch) = chars.next() {
        // Like Studio, keep '<' as a delimiter if it cannot open an HTML tag.
        if ch == '<'
            && !chars.peek().is_some_and(|&next| {
                matches!(next, '=' | '.' | '+' | '-')
                    || next.is_ascii_digit()
                    || matches!(next, ' ' | '\t' | '\n' | '\r' | '\x0c')
            })
        {
            safe.push_str("\\3c ");
        } else if ch == '>' && safe.ends_with("--") {
            safe.push_str("\\3e ");
        } else {
            safe.push(ch);
        }
    }
    safe
}

/// The artboard as Chrome may render it: comments, scripts, embeds, `<base>`, `<meta>`,
/// external, `file:` and path references dropped from URL attributes and CSS; and the CSP
/// as the document's first element.
#[cfg(test)]
pub(crate) fn sanitize_artboard(html: &str) -> Result<String> {
    sanitize_artboard_for_viewport(html, None)
}

pub(super) fn sanitize_artboard_for_viewport(html: &str, viewport: Option<u32>) -> Result<String> {
    let mut current = html.to_owned();
    for _ in 0..SANITIZE_PASSES {
        let next = sanitize_pass_for_viewport(&current, viewport);
        if next == current {
            let budgeted = limit_document_filters(&limit_document_media(&current));
            if budgeted != current {
                current = budgeted;
                continue;
            }
            let current = budgeted;
            return Ok(format!("<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{PREVIEW_CSP}\">{current}"));
        }
        current = next;
    }
    Err("This artboard can't be previewed.".into())
}
