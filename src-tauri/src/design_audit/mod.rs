//! Static design evidence from token pairs and local artboard declarations, not rendered accessibility.
use super::DesignTokens;
use regex::Regex;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::LazyLock,
};

mod css;
mod html_scan;
#[cfg(test)]
mod tests;
use css::{STYLE, ROOT_VARS, html_has_hidden_characters};
pub(super) use css::{
    SourceBlock, source_blocks, decode_style_entities, attr, attribute_ranges, merge_style,
};
pub(super) use html_scan::{Element, scan_html, elements};

/// Longest `id` or `role` the semantic tree echoes; longer values are cut.
const TREE_ATTR_CHARS: usize = 64;
/// Warning (and penalty) for artboards carrying hidden or control characters.
pub(super) const HIDDEN_CHARACTERS_WARNING: &str =
    "Artboard HTML contains hidden or control characters.";
/// Extra score penalty on top of the usual per-warning one for hidden characters.
const HIDDEN_CHARACTERS_PENALTY: usize = 10;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContrastIssue {
    pub pair: String,
    pub ratio: f64,
    pub theme: String,
    pub required: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignAudit {
    pub artboard: String,
    pub score: u8,
    pub token_adherence: u8,
    pub hardcoded_colors: Vec<String>,
    pub contrast_issues: Vec<ContrastIssue>,
    pub warnings: Vec<String>,
    pub node_count: usize,
}

pub(super) fn re(source: &str) -> Regex {
    Regex::new(source).expect("design pattern")
}
static TAGS: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?is)<(/?)([a-z][a-z0-9:-]*)\b((?:"[^"]*"|'[^']*'|[^'">])*)>"#));
static ATTR: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?is)([^\s"'<>/=]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#));
/// Comments and raw-text elements where character references are never decoded by HTML.
static RAW_NO_ENTITIES: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r#"(?is)<!--.*?(?:--!?>|\z)"#,
        r#"|<script(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</script(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<style(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</style(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<noscript(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</noscript(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<iframe(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</iframe(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<noembed(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</noembed(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<noframes(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</noframes(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<xmp(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*?(?:</xmp(?:>|[\t\n\x0c\r /][^>]*>)|\z)|\z)"#,
        r#"|<plaintext(?:[\t\n\x0c\r /](?:"[^"]*"|'[^']*'|[^'">])*?)?(?:>.*|\z)"#,
    ))
});
/// Hex colors, and functional colors whose arguments are only CSS numbers, percentages,
/// angles or `none`, separated by whitespace, commas or a slash. Arbitrary words inside
/// the parentheses never match, so prose cannot reach `hardcoded_colors`.
static COLOR: LazyLock<Regex> = LazyLock::new(|| {
    const ARG: &str =
        r"(?:[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?(?:%|deg|grad|rad|turn)?|none)";
    const SEP: &str = r"(?:\s*[,/]\s*|\s+)";
    re(&format!(
        r"(?i)#(?:[0-9a-f]{{8}}|[0-9a-f]{{6}}|[0-9a-f]{{4}}|[0-9a-f]{{3}})\b|\b(?:rgba?|hsla?|oklch|oklab)\(\s*{ARG}(?:{SEP}{ARG}){{2,3}}\s*\)"
    ))
});
/// One compound selector kept in a contrast `pair`: an optional known tag, then classes
/// and ids. Pseudo-classes are cut off before matching.
static SELECTOR_PART: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:[a-z][a-z0-9]{0,15}|\*)?(?:[.#][A-Za-z_][A-Za-z0-9_-]{0,30})*$"));
const MAX_PAIR_SELECTOR: usize = 40;
/// Tags a kept selector may name, space separated.
const SELECTOR_TAGS: &str = concat!(
    "a abbr address article aside audio b blockquote body button canvas caption ",
    "cite code dd details dialog div dl dt em fieldset figcaption figure footer ",
    "form h1 h2 h3 h4 h5 h6 header hgroup hr html i img input kbd label legend li ",
    "main mark menu meter nav ol optgroup option output p picture pre progress q s ",
    "samp section select small span strong sub summary sup svg table tbody td ",
    "textarea tfoot th thead time tr u ul video",
);

/// The selector shown in a contrast `pair`, reduced to short tag, class and id tokens.
/// Selectors come from untrusted artboard CSS and reach the agent verbatim, so anything
/// else (prose, attribute selectors, unknown words) ends the kept prefix.
pub(super) fn pair_selector(header: &str) -> String {
    if let Some(tag) = header.strip_prefix("inline ") {
        let valid = (1..=16).contains(&tag.len())
            && tag.starts_with(|c: char| c.is_ascii_lowercase())
            && tag
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        return format!("inline {}", if valid { tag } else { "element" });
    }
    let mut kept = String::new();
    for token in header.split(|c: char| c.is_whitespace() || matches!(c, ',' | '>' | '+' | '~')) {
        if token.is_empty() {
            continue;
        }
        let compound = token.split(':').next().unwrap_or_default();
        let tag_len = compound.find(['.', '#']).unwrap_or(compound.len());
        let tag = &compound[..tag_len];
        let known_tag =
            tag.is_empty() || tag == "*" || SELECTOR_TAGS.split(' ').any(|known| known == tag);
        if compound.is_empty()
            || !known_tag
            || !SELECTOR_PART.is_match(compound)
            || kept.len() + compound.len() + 1 > MAX_PAIR_SELECTOR
        {
            break;
        }
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(compound);
        // A pseudo-class or a trailing colon ends the selector: what follows is not kept.
        if compound.len() != token.len() {
            break;
        }
    }
    if kept.is_empty() {
        "rule".into()
    } else {
        kept
    }
}

/// An attribute as the semantic tree shows it: hidden and control characters removed and
/// cut to [`TREE_ATTR_CHARS`], so tree mode never echoes hidden or unbounded strings.
fn tree_attr(attrs: &str, name: &str) -> Option<String> {
    let (value, _) = super::strip_disallowed_invisible(&attr(attrs, name)?, false);
    let value: String = value.chars().take(TREE_ATTR_CHARS).collect();
    (!value.trim().is_empty()).then_some(value)
}

pub fn semantic_tree(html: &str) -> String {
    let nodes = elements(html);
    let mut out = Vec::new();
    for node in nodes.iter().take(200) {
        let id = tree_attr(&node.attrs, "id")
            .map(|s| format!("#{s}"))
            .unwrap_or_default();
        let role = tree_attr(&node.attrs, "role")
            .map(|s| format!(" [{s}]"))
            .unwrap_or_default();
        let label = attr(&node.attrs, "aria-label")
            .or_else(|| attr(&node.attrs, "alt"))
            .unwrap_or_else(|| {
                TAGS.replace_all(&html[node.open_end..node.close_start], " ")
                    .split_whitespace()
                    .take(10)
                    .collect::<Vec<_>>()
                    .join(" ")
            });
        let (label, _) = super::strip_disallowed_invisible(&label, false);
        out.push(format!(
            "{}{}{id}{role} {}",
            "  ".repeat(node.depth.min(12)),
            node.tag,
            label.chars().take(100).collect::<String>()
        ));
    }
    if nodes.len() > 200 {
        out.push(format!("… {} more nodes", nodes.len() - 200));
    }
    out.join("\n")
}

/// Opaque CSS colors used by semantic pairs. Alpha colors cannot establish contrast alone.
pub(super) fn parse_color(value: &str) -> Option<[f64; 3]> {
    let value = value.trim().to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.is_ascii() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let expanded = match hex.len() {
            3 | 4 => hex.chars().map(|c| format!("{c}{c}")).collect::<String>(),
            6 | 8 => hex.to_owned(),
            _ => return None,
        };
        if expanded.len() == 8 && expanded.get(6..) != Some("ff") {
            return None;
        }
        let mut rgb = [0.0; 3];
        for (i, channel) in rgb.iter_mut().enumerate() {
            *channel = u8::from_str_radix(expanded.get(i * 2..i * 2 + 2)?, 16).ok()? as f64 / 255.0;
        }
        return Some(rgb);
    }
    match value.as_str() {
        "black" => return Some([0.0; 3]),
        "white" => return Some([1.0; 3]),
        _ => {}
    }
    let (kind, body) = value.split_once('(')?;
    let body = body.strip_suffix(')')?.replace([',', '/'], " ");
    let parts: Vec<_> = body.split_whitespace().collect();
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    if let Some(alpha) = parts.get(3) {
        let a = alpha.trim_end_matches('%').parse::<f64>().ok()?
            / if alpha.ends_with('%') { 100.0 } else { 1.0 };
        if !a.is_finite() || (a - 1.0).abs() > 1e-6 {
            return None;
        }
    }
    if matches!(kind, "rgb" | "rgba") {
        let mut rgb = [0.0; 3];
        for i in 0..3 {
            rgb[i] = (parts[i].trim_end_matches('%').parse::<f64>().ok()?
                / if parts[i].ends_with('%') {
                    100.0
                } else {
                    255.0
                })
            .clamp(0.0, 1.0);
        }
        return rgb.iter().all(|v| v.is_finite()).then_some(rgb);
    }
    if matches!(kind, "hsl" | "hsla") {
        let h = parts[0]
            .trim_end_matches("deg")
            .parse::<f64>()
            .ok()?
            .rem_euclid(360.0)
            / 60.0;
        let s = parts[1].strip_suffix('%')?.parse::<f64>().ok()? / 100.0;
        let l = parts[2].strip_suffix('%')?.parse::<f64>().ok()? / 100.0;
        if !h.is_finite() || !s.is_finite() || !l.is_finite() {
            return None;
        }
        let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let rgb = match h as u8 {
            0 => [c, x, 0.0],
            1 => [x, c, 0.0],
            2 => [0.0, c, x],
            3 => [0.0, x, c],
            4 => [x, 0.0, c],
            _ => [c, 0.0, x],
        };
        return Some(rgb.map(|v| (v + l - c / 2.0).clamp(0.0, 1.0)));
    }
    None
}

pub fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let luminance = |rgb: [f64; 3]| {
        let linear = rgb.map(|v| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// One theme's color tokens, indexed once per audit: exact names first, then the first
/// token (in name order) whose normalized key matches, so each lookup is O(1).
struct ColorTokens<'a> {
    exact: &'a BTreeMap<String, String>,
    normalized: HashMap<String, &'a str>,
}

impl<'a> ColorTokens<'a> {
    fn new(exact: &'a BTreeMap<String, String>) -> Self {
        let mut normalized = HashMap::with_capacity(exact.len());
        for (name, value) in exact {
            normalized
                .entry(super::token_key(name))
                .or_insert(value.as_str());
        }
        Self { exact, normalized }
    }

    fn get(&self, key: &str) -> Option<&'a str> {
        self.exact
            .get(key)
            .map(String::as_str)
            .or_else(|| self.normalized.get(&super::token_key(key)).copied())
    }
}

fn token_color(map: &ColorTokens, key: &str, depth: usize) -> Option<[f64; 3]> {
    if depth > 8 {
        return None;
    }
    let value = map.get(key)?;
    if let Some(key) = value
        .trim()
        .strip_prefix("var(--color-")
        .and_then(|s| s.strip_suffix(')'))
    {
        return token_color(map, key, depth + 1);
    }
    parse_color(value)
}

pub fn audit(artboard: &str, html: &str, tokens: &DesignTokens) -> DesignAudit {
    let mut css = String::new();
    let mut contrast_blocks = Vec::new();
    for c in STYLE.captures_iter(html) {
        contrast_blocks.extend(source_blocks(&c[1], false));
        // Ignore only custom-property declarations in root rules, not ordinary root styles.
        let block = ROOT_VARS.replace_all(&c[1], |rule: &regex::Captures| {
            if rule[1].split(',').any(|s| s.trim() == ":root") {
                let declarations = rule[2]
                    .split(';')
                    .filter(|d| !d.trim_start().starts_with("--"))
                    .collect::<Vec<_>>()
                    .join(";");
                format!("{}{{{declarations}}}", &rule[1])
            } else {
                rule[0].to_owned()
            }
        });
        css.push_str(&block);
    }
    for node in elements(html) {
        if let Some(style) = attr(&node.attrs, "style") {
            let style = decode_style_entities(&style);
            contrast_blocks.push(SourceBlock {
                header: format!("inline {}", node.tag),
                body: style.clone(),
                theme: None,
                depth: 0,
            });
            css.push_str(&style);
            css.push(';');
        }
    }
    let css = re(r"(?s)/\*.*?\*/").replace_all(&css, "");
    let colors: BTreeSet<String> = COLOR
        .find_iter(&css)
        .map(|m| m.as_str().to_owned())
        .collect();
    let hard_count = COLOR.find_iter(&css).count();
    let vars = re(r"(?i)\bvar\(\s*--([^\s,)]+)")
        .captures_iter(&css)
        .filter(|cap| !cap[1].eq_ignore_ascii_case("pandacode-vh"))
        .count();
    let adherence = if hard_count + vars == 0 {
        100
    } else {
        (vars * 100 / (vars + hard_count)) as u8
    };
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let themes = [
        ("light", ColorTokens::new(&tokens.colors.light)),
        ("dark", ColorTokens::new(&tokens.colors.dark)),
    ];
    for (theme, map) in &themes {
        for (fg, bg) in [
            ("text", "bg"),
            ("text", "surface"),
            ("textMuted", "bg"),
            ("onAccent", "accent"),
        ] {
            match (token_color(map, fg, 0), token_color(map, bg, 0)) {
                (Some(a), Some(b)) => {
                    let ratio = contrast(a, b);
                    if ratio < 4.5 {
                        issues.push(ContrastIssue {
                            pair: format!("{fg}/{bg}"),
                            ratio: (ratio * 100.0).round() / 100.0,
                            theme: (*theme).into(),
                            required: 4.5,
                        });
                    }
                }
                _ => warnings.push(format!(
                    "Cannot evaluate {theme} {fg}/{bg}: use opaque, resolvable color tokens."
                )),
            }
        }
    }
    // Static local evidence: evaluate rules/inline styles declaring both colors.
    // Inheritance, layout, transparency and the full cascade still require a DOM audit.
    let declarations = re(r"(?i)(?:^|;)\s*(color|background(?:-color)?)\s*:\s*([^;]+)");
    for block in contrast_blocks {
        let (mut foreground, mut background) = (None, None);
        for declaration in declarations.captures_iter(&block.body) {
            let value = declaration[2]
                .trim()
                .trim_end_matches("!important")
                .trim()
                .to_owned();
            if declaration[1].eq_ignore_ascii_case("color") {
                foreground = Some(value);
            } else {
                background = Some(value);
            }
        }
        let (Some(fg), Some(bg)) = (foreground, background) else {
            continue;
        };
        for (theme, map) in &themes {
            if block.theme.is_some_and(|active| active != *theme) {
                continue;
            }
            let resolve = |value: &str| {
                if let Some(key) = value
                    .strip_prefix("var(--color-")
                    .and_then(|v| v.strip_suffix(')'))
                {
                    token_color(map, key.trim(), 0)
                } else {
                    parse_color(value)
                }
            };
            if let (Some(a), Some(b)) = (resolve(&fg), resolve(&bg)) {
                let ratio = contrast(a, b);
                if ratio < 4.5 {
                    issues.push(ContrastIssue {
                        pair: format!("{}: color/background", pair_selector(&block.header)),
                        ratio: (ratio * 100.0).round() / 100.0,
                        theme: (*theme).into(),
                        required: 4.5,
                    });
                }
            }
        }
    }
    if re(r"(?i)<script\b").is_match(html) {
        warnings.push("Scripts are blocked in artboards.".into());
    }
    if re(r#"(?is)(?:src|href|poster|srcset)\s*=\s*["']?\s*(?:https?:)?//|url\(\s*["']?\s*(?:https?:)?//|@import\b"#).is_match(html) { warnings.push("External assets are blocked; embed data assets and inline CSS.".into()); }
    if !elements(html).iter().any(|n| {
        n.tag == "meta"
            && attr(&n.attrs, "name").is_some_and(|s| s.eq_ignore_ascii_case("artboard-width"))
    }) {
        warnings.push("Missing artboard-width meta; preview defaults to 1280px.".into());
    }
    if html.to_ascii_lowercase().contains("lorem ipsum") {
        warnings.push("Replace lorem ipsum with realistic content.".into());
    }
    if re(r"(?i)font-size\s*:\s*[\d.]+px\b")
        .find_iter(&css)
        .count()
        > 3
    {
        warnings.push("Excessive hardcoded font sizes; use type scale tokens.".into());
    }
    let hidden = html_has_hidden_characters(html);
    if hidden {
        warnings.push(HIDDEN_CHARACTERS_WARNING.into());
    }
    let penalty = colors.len().min(10) * 3
        + issues.len() * 8
        + warnings.len() * 3
        + if hidden { HIDDEN_CHARACTERS_PENALTY } else { 0 };
    DesignAudit {
        artboard: artboard.into(),
        score: 100usize.saturating_sub(penalty) as u8,
        token_adherence: adherence,
        hardcoded_colors: colors.into_iter().collect(),
        contrast_issues: issues,
        warnings,
        node_count: elements(html).len(),
    }
}
