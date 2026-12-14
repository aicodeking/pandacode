//! The shared hostile-artboard corpus (`tests/fixtures/design-sanitizer-corpus.json`), also
//! asserted against Studio's `src/design-tokens.ts` and the benchmark's `audit.mjs` by
//! `tests/design-sanitizer-parity.test.mjs`. The checks are the shared verdicts, not bytes.
use super::*;
use serde_json::Value;
use std::sync::LazyLock;

const CORPUS: &str = include_str!("../../../tests/fixtures/design-sanitizer-corpus.json");

static TAG: LazyLock<regex::Regex> =
    LazyLock::new(|| pattern(r#"<([A-Za-z][^\t\n\x0c\r />]*)((?:"[^"]*"|'[^']*'|[^'">])*)>"#));
static ATTR: LazyLock<regex::Regex> = LazyLock::new(|| {
    pattern(
        r#"([^\t\n\x0c\r /"'>=][^\t\n\x0c\r />=]*)(?:[\t\n\x0c\r ]*=[\t\n\x0c\r ]*("[^"]*"|'[^']*'|[^\t\n\x0c\r >]*))?"#,
    )
});
static STYLE_TEXT: LazyLock<regex::Regex> =
    LazyLock::new(|| pattern(r"(?is)<style\b[^>]*>(.*?)(?:</style|\z)"));
static CSS_COMMENT_RE: LazyLock<regex::Regex> = LazyLock::new(|| pattern(r"(?s)/\*.*?(?:\*/|\z)"));
static CSS_HEX_ESCAPE: LazyLock<regex::Regex> =
    LazyLock::new(|| pattern(r"\\([0-9a-fA-F]{1,6})[\t\n\x0c\r ]?"));
static CSS_EXTERNAL_LOADER: LazyLock<regex::Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)@import|\b(?:url|image|image-set|-webkit-image-set|cross-fade|element|src)\(\s*["']?\s*(?:[a-z][a-z0-9+.-]*:|//)"#,
    )
});
static FILTER_DECLARATION: LazyLock<regex::Regex> = LazyLock::new(|| {
    pattern(r"(?i)(?:^|[{;}])[\t\n\x0c\r ]*(?:-webkit-)?(?:backdrop-)?filter[\t\n\x0c\r ]*:")
});
static FILTER_FUNCTION: LazyLock<regex::Regex> =
    LazyLock::new(|| pattern(r"(?i)(?:^|[^A-Za-z0-9_-])(blur|drop-shadow)\("));
static PLAIN_LENGTH_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    pattern(r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?([a-zA-Z%]*)$")
});
static SHADOW_DECLARATION: LazyLock<regex::Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)(?:^|[{;}])[\t\n\x0c\r ]*((?:-webkit-)?box-shadow|text-shadow|--shadow[\w-]*)[\t\n\x0c\r ]*:([^;{}]*)",
    )
});
static SHADOW_TOKEN_REFERENCE: LazyLock<regex::Regex> =
    LazyLock::new(|| pattern(r"(?i)^var\([\t\n\x0c\r ]*--shadow[\w-]*[\t\n\x0c\r ]*\)$"));
static REGION_LENGTH: LazyLock<regex::Regex> = LazyLock::new(|| {
    pattern(
        r"^[\t\n\x0c\r ]*([+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)(%|px)?[\t\n\x0c\r ]*$",
    )
});
const PRIMITIVE_PARAMS: &[&str] = &[
    "stddeviation",
    "radius",
    "scale",
    "numoctaves",
    "order",
    "kernelmatrix",
    "surfacescale",
    "kernelunitlength",
    "basefrequency",
];
const FILTER_ELEMENT_PARAMS: &[&str] = &["x", "y", "width", "height", "primitiveunits"];
const RUST_CSP_PREFIX: &str = "<!doctype html><meta http-equiv=\"Content-Security-Policy\"";

struct Attr {
    name: String,
    value: String,
    valued: bool,
}

fn attrs(raw: &str) -> Vec<Attr> {
    ATTR.captures_iter(raw)
        .map(|c| {
            let value = c.get(2).map_or("", |m| m.as_str());
            let value = value
                .strip_prefix(['"', '\''])
                .map_or(value, |v| &v[..v.len().saturating_sub(1)]);
            Attr {
                name: c[1].to_ascii_lowercase(),
                value: decode_char_refs(value),
                valued: c.get(2).is_some(),
            }
        })
        .collect()
}

fn css_loads_external(css: &str) -> bool {
    // A comment separates tokens (`u/**/rl(` is not `url(`).
    let css = CSS_COMMENT_RE.replace_all(css, " ");
    let css = CSS_HEX_ESCAPE.replace_all(&css, |c: &regex::Captures<'_>| {
        u32::from_str_radix(&c[1], 16)
            .ok()
            .and_then(char::from_u32)
            .map_or_else(String::new, String::from)
    });
    CSS_EXTERNAL_LOADER.is_match(&css.replace('\\', ""))
}

fn uncomment(css: &str) -> String {
    CSS_COMMENT_RE.replace_all(css, "").into_owned()
}

fn close_paren(css: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (i, b) in css.bytes().enumerate().skip(open) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    css.len()
}

fn components(args: &str) -> Vec<&str> {
    let bytes = args.as_bytes();
    let (mut parts, mut start, mut i) = (Vec::new(), None, 0);
    while i <= bytes.len() {
        if i == bytes.len() || matches!(bytes[i], b'\t' | b'\n' | 0x0c | b'\r' | b' ') {
            if let Some(from) = start.take() {
                parts.push(&args[from..i]);
            }
        } else {
            start.get_or_insert(i);
            if bytes[i] == b'(' {
                i = close_paren(args, i);
            }
        }
        i += 1;
    }
    parts
}

fn radius_bounded(fixture: &Value, radius: &str) -> bool {
    let max = fixture["filterBudget"]["maxBlurPx"]
        .as_f64()
        .expect("maxBlurPx");
    length_bounded(radius, max)
}

fn length_bounded(radius: &str, max: f64) -> bool {
    if let Some(plain) = PLAIN_LENGTH_RE.captures(radius) {
        return plain[1].is_empty()
            || (plain[1].eq_ignore_ascii_case("px")
                && radius[..radius.len() - 2]
                    .parse::<f64>()
                    .is_ok_and(|v| v <= max));
    }
    radius.len() > 4
        && radius[..4].eq_ignore_ascii_case("min(")
        && radius.ends_with(&format!(", {max}px)"))
}

fn has_prefix(text: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|p| {
        text.len() >= p.len()
            && text.is_char_boundary(p.len())
            && text[..p.len()].eq_ignore_ascii_case(p)
    })
}

/// Unbounded blur radii in one CSS context (see the corpus's filter-budget check).
fn radius_violations(fixture: &Value, css: &str) -> Vec<String> {
    let css = uncomment(css);
    let mut found = Vec::new();
    for function in FILTER_FUNCTION.captures_iter(&css) {
        let open = function.get(0).expect("match").end() - 1;
        let args = &css[open + 1..close_paren(&css, open)];
        if function[1].eq_ignore_ascii_case("blur") {
            let radius = args.trim();
            if !radius.is_empty() && !radius_bounded(fixture, radius) {
                found.push(format!("blur({args})"));
            }
            continue;
        }
        let parts = components(args);
        let lengths: Vec<_> = parts
            .iter()
            .filter(|p| {
                PLAIN_LENGTH_RE.is_match(p) || has_prefix(p, &["calc(", "min(", "max(", "clamp("])
            })
            .collect();
        let unbounded = match lengths.get(2) {
            Some(radius) => !radius_bounded(fixture, radius),
            None => parts
                .iter()
                .any(|p| has_prefix(p, &["var(", "env(", "attr(", "if("])),
        };
        if unbounded {
            found.push(format!("drop-shadow({args})"));
        }
    }
    found
}

/// Every shadow declaration in one CSS context as `name:value` (comments read as nothing;
/// mirrors `shadowDeclarations` in tests/design-sanitizer-parity.test.mjs).
fn shadow_declarations(css: &str) -> Vec<String> {
    SHADOW_DECLARATION
        .captures_iter(&uncomment(css))
        .map(|c| format!("{}:{}", c[1].to_ascii_lowercase(), c[2].trim()))
        .collect()
}

/// Every shadow declaration of a document: stylesheets first, then style attributes.
fn document_shadows(html: &str) -> Vec<String> {
    let mut found: Vec<String> = STYLE_TEXT
        .captures_iter(html)
        .flat_map(|style| shadow_declarations(&style[1]))
        .collect();
    for tag in TAG.captures_iter(html) {
        for attr in attrs(&tag[2]) {
            if attr.name.rsplit(':').next() == Some("style") {
                found.extend(shadow_declarations(&attr.value));
            }
        }
    }
    found
}

/// Shadow layers over the corpus's shadowBudget in one declaration.
fn shadow_violations(fixture: &Value, declaration: &str) -> Vec<String> {
    let budget = &fixture["shadowBudget"];
    let max_layers = budget["maxLayers"].as_u64().expect("maxLayers") as usize;
    let max_spread = budget["maxSpreadPx"].as_f64().expect("maxSpreadPx");
    let token = declaration.starts_with("--");
    let value = declaration.split_once(':').map_or("", |(_, v)| v);
    let value = value.split('!').next().unwrap_or_default();
    let (mut layers, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (i, b) in value.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                layers.push(&value[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    layers.push(&value[start..]);
    let mut found = Vec::new();
    if layers.len() > max_layers {
        found.push(format!("{} shadow layers in {declaration}", layers.len()));
    }
    let allow_token_reference = !token && layers.len() == 1;
    for layer in layers {
        let parts = components(layer);
        let lengths: Vec<_> = parts
            .iter()
            .filter(|p| {
                PLAIN_LENGTH_RE.is_match(p) || has_prefix(p, &["calc(", "min(", "max(", "clamp("])
            })
            .collect();
        let opaque = parts
            .iter()
            .position(|p| has_prefix(p, &["var(", "env(", "attr(", "if("]));
        let bounded = match lengths.get(2) {
            Some(blur) => {
                let blur_at = parts.iter().position(|p| p == *blur).expect("blur part");
                radius_bounded(fixture, blur)
                    && lengths.get(3).is_none_or(|s| length_bounded(s, max_spread))
                    && opaque.is_none_or(|at| {
                        at > blur_at
                            && (declaration.starts_with("text-shadow:")
                                || lengths.get(3).is_some_and(|spread| {
                                    parts.iter().position(|p| p == *spread).is_some_and(|spread_at| at > spread_at)
                                }))
                    })
            }
            None => {
                opaque.is_none()
                    || (allow_token_reference && parts.len() == 1 && SHADOW_TOKEN_REFERENCE.is_match(parts[0]))
            }
        };
        if !bounded {
            found.push(format!("shadow layer {} in {declaration}", layer.trim()));
        }
    }
    found
}

/// Kept filter declarations and SVG filter primitive start tags (mirrors `filterCounts` in
/// tests/design-sanitizer-parity.test.mjs).
fn filter_counts(fixture: &Value, html: &str) -> (usize, usize) {
    let primitives_list = strings(fixture, "filterPrimitives");
    let (mut declarations, mut primitives) = (0, 0);
    for tag in TAG.captures_iter(html) {
        if primitives_list.contains(&tag[1].to_ascii_lowercase()) {
            primitives += 1;
        }
        for attr in attrs(&tag[2]) {
            match attr.name.rsplit(':').next().unwrap_or_default() {
                "style" => {
                    declarations += FILTER_DECLARATION
                        .find_iter(&uncomment(&attr.value))
                        .count()
                }
                "filter" if attr.valued => declarations += 1,
                _ => {}
            }
        }
    }
    for style in STYLE_TEXT.captures_iter(html) {
        declarations += FILTER_DECLARATION.find_iter(&uncomment(&style[1])).count();
    }
    (declarations, primitives)
}

fn svg_items(value: &str) -> Vec<&str> {
    value
        .split(['\t', '\n', '\x0c', '\r', ' ', ','])
        .filter(|part| !part.is_empty())
        .collect()
}

/// Every kept SVG filter parameter as `tag attr=value`, in document order (mirrors
/// `filterParams` in tests/design-sanitizer-parity.test.mjs).
fn filter_params(fixture: &Value, html: &str) -> Vec<String> {
    let primitives = strings(fixture, "filterPrimitives");
    let mut found = Vec::new();
    for tag in TAG.captures_iter(html) {
        let name = tag[1].to_ascii_lowercase();
        let params = if name == "filter" {
            FILTER_ELEMENT_PARAMS
        } else if primitives.contains(&name) {
            PRIMITIVE_PARAMS
        } else {
            continue;
        };
        for attr in attrs(&tag[2]) {
            if attr.valued && params.contains(&attr.name.as_str()) {
                found.push(format!("{name} {}={}", attr.name, attr.value));
            }
        }
    }
    found
}

/// SVG filter parameters over the corpus's filterParamBudget (see the filter-params check).
fn filter_param_violations(fixture: &Value, html: &str) -> Vec<String> {
    let budget = |key: &str| fixture["filterParamBudget"][key].as_f64().expect(key);
    let caps = [
        ("stddeviation", "FILTER_STD_DEVIATION_MAX", 2),
        ("radius", "FILTER_MORPHOLOGY_RADIUS_MAX", 2),
        ("scale", "FILTER_DISPLACEMENT_SCALE_MAX", 1),
        ("numoctaves", "FILTER_NUM_OCTAVES_MAX", 1),
        ("order", "FILTER_CONVOLVE_ORDER_MAX", 2),
        ("surfacescale", "FILTER_SURFACE_SCALE_MAX", 1),
        ("basefrequency", "FILTER_BASE_FREQUENCY_MAX", 2),
    ];
    let primitives = strings(fixture, "filterPrimitives");
    let number = |text: &str| PLAIN_LENGTH_RE.captures(text).filter(|c| c[1].is_empty()).and_then(|_| text.parse::<f64>().ok());
    let mut found = Vec::new();
    for tag in TAG.captures_iter(html) {
        let name = tag[1].to_ascii_lowercase();
        let attrs = attrs(&tag[2]);
        // The parser keeps an attribute's first occurrence, valued or not.
        let first = |key: &str| attrs.iter().find(|a| a.name == key).map(|a| a.value.as_str());
        for attr in attrs.iter().filter(|a| a.valued) {
            let key = attr.name.as_str();
            let bad = if name == "filter" {
                let region = REGION_LENGTH.captures(&attr.value);
                match key {
                    "primitiveunits" => attr.value != "userSpaceOnUse",
                    "x" | "y" | "width" | "height" => !region.is_some_and(|length| {
                        let n: f64 = length[1].parse().expect("region number");
                        let unit = length.get(2).map_or("", |u| u.as_str());
                        let percent = if unit == "%" { 1.0 } else { 100.0 };
                        if unit != "%" && first("filterunits") == Some("userSpaceOnUse") {
                            n.abs() <= budget("FILTER_REGION_MAX_USER_SPACE")
                        } else if matches!(key, "width" | "height") {
                            unit != "px" && n <= budget("FILTER_REGION_MAX_PERCENT") / percent
                        } else {
                            unit != "px" && n >= budget("FILTER_REGION_MIN_PERCENT") / percent
                        }
                    }),
                    _ => false,
                }
            } else if primitives.contains(&name) {
                let items = svg_items(&attr.value);
                let numbers: Option<Vec<f64>> = items.iter().map(|item| number(item)).collect();
                let numbers = numbers.filter(|n| !n.is_empty());
                match key {
                    "kernelunitlength" => true,
                    "kernelmatrix" => {
                        let order: Vec<f64> = svg_items(first("order").unwrap_or("3"))
                            .iter()
                            .map(|item| item.parse().unwrap_or(f64::NAN))
                            .collect();
                        let cells = order[0] * order.get(1).copied().unwrap_or(order[0]);
                        numbers.is_none_or(|n| n.len() as f64 != cells)
                    }
                    _ => caps.iter().find(|(param, ..)| *param == key).is_some_and(
                        |&(_, cap, most)| {
                            numbers.is_none_or(|n| {
                                n.len() > most || n.iter().any(|v| v.abs() > budget(cap))
                            })
                        },
                    ),
                }
            } else {
                false
            };
            if bad {
                found.push(format!("{name} {key}={}", attr.value));
            }
        }
    }
    found
}

fn strings(fixture: &Value, key: &str) -> Vec<String> {
    fixture[key]
        .as_array()
        .unwrap_or_else(|| panic!("fixture {key}"))
        .iter()
        .map(|v| v.as_str().expect("string").to_owned())
        .collect()
}

/// Every broken expectation of `checks` in sanitized `html`.
fn violations(fixture: &Value, checks: &[&str], html: &str) -> Vec<String> {
    let blocked = strings(fixture, "blockedElements");
    let url_attrs = strings(fixture, "urlAttributes");
    let css_attrs = strings(fixture, "cssAttributes");
    let mut found = Vec::new();
    for tag in TAG.captures_iter(html) {
        let name = tag[1].to_ascii_lowercase();
        let attrs = attrs(&tag[2]);
        if checks.contains(&"no-blocked-elements")
            && (blocked.contains(&name)
                || (name == "meta" && attrs.iter().any(|a| a.name == "http-equiv")))
        {
            found.push(format!("blocked <{name}>"));
        }
        for attr in &attrs {
            let local = attr.name.rsplit(':').next().unwrap_or_default();
            if checks.contains(&"no-event-handlers")
                && local.len() > 2
                && local.starts_with("on")
                && local.as_bytes()[2].is_ascii_alphabetic()
            {
                found.push(format!("handler {}", attr.name));
            }
            if !checks.contains(&"no-external-urls") {
                continue;
            }
            let value = attr.value.trim();
            let css = css_attrs.iter().any(|c| c == local);
            let inert_url = value.is_empty()
                || value.starts_with('#')
                || value.to_ascii_lowercase().starts_with("data:image/")
                || (css && !value.contains(':') && !value.contains("//"));
            if (attr.name == "xml:base" && !value.is_empty())
                || (css && css_loads_external(value))
                || (url_attrs.iter().any(|u| u == local) && !inert_url)
            {
                found.push(format!("url {}={value}", attr.name));
            }
        }
    }
    if checks.contains(&"no-external-urls") {
        for style in STYLE_TEXT.captures_iter(html) {
            if css_loads_external(&style[1]) {
                found.push(format!("css loader in {}", &style[1]));
            }
        }
    }
    if checks.contains(&"filter-budget") {
        let budget = &fixture["filterBudget"];
        let limit = |key: &str| budget[key].as_u64().expect("filter budget") as usize;
        let (declarations, primitives) = filter_counts(fixture, html);
        if declarations > limit("declarations") {
            found.push(format!("{declarations} filter declarations"));
        }
        if primitives > limit("primitives") {
            found.push(format!("{primitives} filter primitives"));
        }
        for style in STYLE_TEXT.captures_iter(html) {
            found.extend(radius_violations(fixture, &style[1]));
        }
        for tag in TAG.captures_iter(html) {
            for attr in attrs(&tag[2]) {
                if css_attrs
                    .iter()
                    .any(|c| c == attr.name.rsplit(':').next().unwrap_or_default())
                {
                    found.extend(radius_violations(fixture, &attr.value));
                }
            }
        }
    }
    if checks.contains(&"shadow-budget") {
        for declaration in document_shadows(html) {
            found.extend(shadow_violations(fixture, &declaration));
        }
    }
    if checks.contains(&"filter-params") {
        found.extend(filter_param_violations(fixture, html));
    }
    found
}

#[test]
fn shared_sanitizer_corpus_meets_every_expectation() {
    let fixture: Value = serde_json::from_str(CORPUS).expect("corpus JSON");
    let entries = fixture["entries"].as_array().expect("entries");
    assert!(entries.len() >= 60, "corpus has {} entries", entries.len());
    let mut failures = Vec::new();
    for entry in entries {
        let id = entry["id"].as_str().expect("id");
        let html = entry["html"].as_str().expect("html");
        let checks: Vec<&str> = entry["expect"]
            .as_array()
            .expect("expect")
            .iter()
            .map(|c| c.as_str().expect("check"))
            .collect();
        assert!(!checks.is_empty(), "{id} has no expectation");
        // Refusing to preview is a safe verdict too.
        let Ok(out) = sanitize_artboard(html) else {
            continue;
        };
        let body = out
            .strip_prefix(RUST_CSP_PREFIX)
            .and_then(|rest| rest.split_once('>'))
            .map(|(_, rest)| rest)
            .unwrap_or_else(|| panic!("{id}: missing screenshot CSP prefix in {out}"));
        let mut broken = violations(&fixture, &checks, body);
        // Parity: every sanitizer keeps exactly the corpus's filter declaration and primitive counts.
        if let Some(expected) = entry.get("filterCounts") {
            let counts = filter_counts(&fixture, body);
            let want = |key: &str| expected[key].as_u64().expect("filterCounts") as usize;
            if counts != (want("declarations"), want("primitives")) {
                broken.push(format!("filter counts {counts:?}, expected {expected}"));
            }
        }
        // Parity: every sanitizer budgets each shadow declaration to exactly the corpus's value.
        if let Some(expected) = entry.get("shadowValues") {
            let expected: Vec<String> =
                serde_json::from_value(expected.clone()).expect("shadowValues");
            let shadows = document_shadows(body);
            if shadows != expected {
                broken.push(format!("shadows {shadows:?}, expected {expected:?}"));
            }
        }
        // Parity: every sanitizer keeps exactly the corpus's SVG filter parameters.
        if let Some(expected) = entry.get("filterParams") {
            let expected: Vec<String> =
                serde_json::from_value(expected.clone()).expect("filterParams");
            let params = filter_params(&fixture, body);
            if params != expected {
                broken.push(format!("filter params {params:?}, expected {expected:?}"));
            }
        }
        if !broken.is_empty() {
            failures.push(format!("{id}: {broken:?}\n  in:  {html}\n  out: {body}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn corpus_checker_flags_unsanitized_payloads() {
    // The checker must catch what it guards against, or the corpus test proves nothing.
    let fixture: Value = serde_json::from_str(CORPUS).expect("corpus JSON");
    let all = [
        "no-event-handlers",
        "no-external-urls",
        "no-blocked-elements",
        "filter-budget",
        "shadow-budget",
        "filter-params",
    ];
    let over_declarations = r#"<i style="filter:none"></i>"#.repeat(33);
    let over_primitives = format!("<svg><filter>{}</filter></svg>", "<feFlood/>".repeat(17));
    let at_declarations = r#"<i style="filter:none"></i>"#.repeat(32);
    let at_primitives = format!("<svg><filter>{}</filter></svg>", "<feFlood/>".repeat(16));
    let layers = |n: usize| {
        format!(
            "<style>a{{box-shadow:{} !important}}</style>",
            vec!["0 1px red"; n].join(",")
        )
    };
    let (over_layers, at_layers) = (layers(5), layers(4));
    for html in [
        r#"<img src=x onerror="a()">"#,
        r#"<img src="https://evil.example/a.png">"#,
        r#"<svg xml:base="https://evil.example/"></svg>"#,
        r#"<style>p{background:\75rl(//evil.example/a)}</style>"#,
        r#"<p style="background:url(&quot;https://evil.example/a&quot;)">x</p>"#,
        r#"<style>@import "x.css";</style>"#,
        r#"<meta http-equiv="refresh" content="0">"#,
        "<SCRIPT>a()</SCRIPT>",
        r#"<p style="filter:blur(25px)">x</p>"#,
        r#"<svg><rect filter="drop-shadow(0 0 1em red)"/></svg>"#,
        "<style>a{filter:drop-shadow(var(--s))}</style>",
        &over_declarations,
        &over_primitives,
        r#"<p style="text-shadow:0 0 25px red">x</p>"#,
        "<style>a{box-shadow:0 0 2px 65px red}</style>",
        "<style>a{box-shadow:var(--s)}</style>",
        "<style>a{box-shadow:0 0 var(--r) red}</style>",
        "<style>a{--shadow-a:var(--shadow-b)}</style>",
        "<style>a{box-shadow:var(--shadow-md), var(--shadow-md)}</style>",
        "<style>a{text-shadow:0 0 2px red, var(--shadow-md) !important}</style>",
        &over_layers,
        r#"<svg><filter><feMorphology radius="9"/></filter></svg>"#,
        r#"<svg><filter><FEGAUSSIANBLUR stdDeviation="1 25"/></filter></svg>"#,
        r#"<svg><filter><feTurbulence numOctaves="5"/></filter></svg>"#,
        r#"<svg><filter><feDisplacementMap scale="-51"/></filter></svg>"#,
        r#"<svg><filter><feDiffuseLighting surfaceScale="-11"/></filter></svg>"#,
        r#"<svg><filter><feTurbulence baseFrequency="-.5 -2" numOctaves="-5"/></filter></svg>"#,
        r#"<svg><filter><feConvolveMatrix order="3" kernelMatrix="1 1"/></filter></svg>"#,
        r#"<svg><filter><feDiffuseLighting kernelUnitLength="1"/></filter></svg>"#,
        r#"<svg><filter><feGaussianBlur stdDeviation="1px"/></filter></svg>"#,
        r#"<svg><filter width="201%"></filter></svg>"#,
        r#"<svg><filter x="-0.6"></filter></svg>"#,
        r#"<svg><filter width="10px"></filter></svg>"#,
        r#"<svg><filter filterUnits="userSpaceOnUse" width="4097"></filter></svg>"#,
        r#"<svg><filter primitiveUnits="objectBoundingBox"></filter></svg>"#,
    ] {
        assert!(!violations(&fixture, &all, html).is_empty(), "{html}");
    }
    // Every filter-params entry is over its caps before sanitizing.
    for entry in fixture["entries"].as_array().expect("entries") {
        if entry["category"] == "filter-params" {
            let html = entry["html"].as_str().expect("html");
            assert!(!violations(&fixture, &["filter-params"], html).is_empty(), "{html}");
        }
    }
    for html in [
        r##"<a href="#ok">x</a><svg><rect fill="url(#g)"/></svg>"##,
        r#"<p data-u="https://evil.example/a">x</p><style>p{color:red}</style>"#,
        r#"<img src="data:image/png;base64,AAAA">"#,
        "<style>a{filter:blur(24px) drop-shadow(0 300px 2px red) drop-shadow(0 0 min(2em, 24px) var(--c)) blur()}</style>",
        &at_declarations,
        &at_primitives,
        r#"<p style="text-shadow:0 0 24px red, 1px 1px 2px var(--c)">x</p>"#,
        "<style>a{box-shadow:inset 0 0 min(2em, 24px) min(9em, 64px) var(--c);--shadow-md:none}b{box-shadow:var(--shadow-md) !important}</style>",
        &at_layers,
        r#"<svg><filter x="-50%" width="200%" height="2"><feMorphology radius="3 2"/><feTurbulence baseFrequency="1 .5" numOctaves="4"/></filter></svg>"#,
        r#"<svg><filter><feDisplacementMap scale="-50"/><feSpecularLighting surfaceScale="-10"/><feTurbulence baseFrequency="-1 .5"/></filter></svg>"#,
        r#"<svg><filter filterUnits="userSpaceOnUse" x="-4096" width="4096px"><feConvolveMatrix order="2" kernelMatrix="1,0 0,1"/></filter></svg>"#,
    ] {
        assert_eq!(
            violations(&fixture, &all, html),
            Vec::<String>::new(),
            "{html}"
        );
    }
}

#[test]
fn corpus_filter_param_budget_matches_the_native_constants() {
    let fixture: Value = serde_json::from_str(CORPUS).expect("corpus JSON");
    let budget = fixture["filterParamBudget"].as_object().expect("filterParamBudget");
    let native = [
        ("FILTER_STD_DEVIATION_MAX", FILTER_STD_DEVIATION_MAX),
        ("FILTER_MORPHOLOGY_RADIUS_MAX", FILTER_MORPHOLOGY_RADIUS_MAX),
        ("FILTER_DISPLACEMENT_SCALE_MAX", FILTER_DISPLACEMENT_SCALE_MAX),
        ("FILTER_NUM_OCTAVES_MAX", FILTER_NUM_OCTAVES_MAX),
        ("FILTER_CONVOLVE_ORDER_MAX", FILTER_CONVOLVE_ORDER_MAX),
        ("FILTER_SURFACE_SCALE_MAX", FILTER_SURFACE_SCALE_MAX),
        ("FILTER_BASE_FREQUENCY_MAX", FILTER_BASE_FREQUENCY_MAX),
        ("FILTER_REGION_MAX_PERCENT", FILTER_REGION_MAX_PERCENT),
        ("FILTER_REGION_MIN_PERCENT", FILTER_REGION_MIN_PERCENT),
        ("FILTER_REGION_MAX_USER_SPACE", FILTER_REGION_MAX_USER_SPACE),
    ];
    assert_eq!(budget.len(), native.len());
    for (name, value) in native {
        assert_eq!(budget[name].as_f64(), Some(value), "{name}");
    }
}
