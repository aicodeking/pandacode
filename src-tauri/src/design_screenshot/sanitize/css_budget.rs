//! CSS filter and shadow budgets: tokenizing CSS values and capping lengths and layers.
use super::*;

pub(super) static PLAIN_LENGTH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    pattern(r"^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?([a-zA-Z%]*)$")
});

pub(super) fn css_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// CSS name bytes as Chrome tokenizes them: any non-ASCII code point continues a name.
pub(super) fn filter_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || b >= 0x80
}

/// After a `\` escape body ending at `at`: one optional whitespace (CRLF counts as one).
pub(super) fn after_escape_space(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at) {
        Some(b'\r') if bytes.get(at + 1) == Some(&b'\n') => at + 2,
        Some(&b) if css_space(b) => at + 1,
        _ => at,
    }
}

pub(super) fn css_hex_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end - start < 6 && bytes.get(end).is_some_and(u8::is_ascii_hexdigit) {
        end += 1;
    }
    end
}

/// The end of the CSS string at `start`; a raw newline ends a bad string.
pub(super) fn css_string_end(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r' | 0x0c) {
        let ch = bytes[i];
        i += 1;
        if ch == quote {
            break;
        }
        if ch != b'\\' || i == bytes.len() {
            continue;
        }
        let hex_end = css_hex_end(bytes, i);
        i = if hex_end == i {
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i + 2
            } else {
                i + 1
            }
        } else {
            after_escape_space(bytes, hex_end)
        };
    }
    // A non-hex escape may have stopped inside a multi-byte character.
    while !css.is_char_boundary(i) {
        i += 1;
    }
    i
}

pub(super) fn css_escape_end(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let i = start + 1;
    if i >= bytes.len() {
        return i.min(bytes.len());
    }
    let hex_end = css_hex_end(bytes, i);
    if hex_end > i {
        return after_escape_space(bytes, hex_end);
    }
    if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
        return i + 2;
    }
    i + css[i..].chars().next().map_or(1, char::len_utf8)
}

/// Skips a string, comment or escape at `i`.
pub(super) fn skip_css_non_code(css: &str, i: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    match bytes.get(i)? {
        b'"' | b'\'' => Some(css_string_end(css, i)),
        b'/' if bytes.get(i + 1) == Some(&b'*') => Some(
            css[i + 2..]
                .find("*/")
                .map_or(css.len(), |end| i + 2 + end + 2),
        ),
        b'\\' => Some(css_escape_end(css, i)),
        _ => None,
    }
}

/// The `)` closing the parenthesis at `open`, or the end of the text when it never closes.
pub(super) fn css_close_paren(css: &str, open: usize) -> usize {
    let bytes = css.as_bytes();
    let (mut depth, mut i) = (0usize, open);
    while i < bytes.len() {
        if let Some(next) = skip_css_non_code(css, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    css.len()
}

pub(super) fn trim_css(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_ascii() && css_space(c as u8))
}

/// A capped radius, or `None` when it is already bounded: a plain px length up to the cap, a
/// unitless number (0, or invalid anyway) or `min(…, 24px)`. Anything else is wrapped in `min()`.
pub(super) fn capped_radius(radius: &str) -> Option<String> {
    capped_length(radius, FILTER_BLUR_MAX_PX)
}

/// [`capped_radius`] with another cap.
pub(super) fn capped_length(radius: &str, max: f64) -> Option<String> {
    if let Some(plain) = PLAIN_LENGTH.captures(radius) {
        let unit = plain[1].to_ascii_lowercase();
        if unit.is_empty() {
            return None;
        }
        if unit == "px" {
            let value = radius[..radius.len() - 2].parse::<f64>().unwrap_or(0.0);
            return (value > max).then(|| format!("{max}px"));
        }
    }
    let cap = format!(", {max}px)");
    let capped = radius.len() >= 4
        && radius.is_char_boundary(4)
        && radius[..4].eq_ignore_ascii_case("min(")
        && radius.ends_with(&cap)
        && css_close_paren(radius, 3) == radius.len() - 1;
    (!capped).then(|| format!("min({radius}{cap}"))
}

/// Top-level whitespace-separated components of a function's arguments.
pub(super) fn css_components(text: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if css_space(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && !css_space(bytes[i]) {
            i = match skip_css_non_code(text, i) {
                Some(next) => next,
                None if bytes[i] == b'(' => css_close_paren(text, i) + 1,
                None => i + 1,
            };
        }
        parts.push(start..i.min(bytes.len()));
    }
    parts
}

pub(super) enum FilterArgs {
    Keep,
    Drop,
    Replace(String),
}

pub(super) fn has_prefix(text: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        text.len() >= prefix.len()
            && text.is_char_boundary(prefix.len())
            && text[..prefix.len()].eq_ignore_ascii_case(prefix)
    })
}

/// `blur()`/`drop-shadow()` arguments with the radius capped. A `drop-shadow()` with fewer
/// than three explicit lengths whose radius may come from `var()`/`env()`/`attr()`/`if()` goes.
pub(super) fn budget_filter_arguments(name: &str, args: &str) -> FilterArgs {
    if name == "blur" {
        let radius = trim_css(args);
        return match (!radius.is_empty())
            .then(|| capped_radius(radius))
            .flatten()
        {
            Some(capped) => FilterArgs::Replace(capped),
            None => FilterArgs::Keep,
        };
    }
    let parts = css_components(args);
    let lengths: Vec<_> = parts
        .iter()
        .filter(|part| {
            let text = &args[(*part).clone()];
            PLAIN_LENGTH.is_match(text) || has_prefix(text, MATH_LENGTH)
        })
        .collect();
    let Some(radius) = lengths.get(2) else {
        let opaque = parts
            .iter()
            .any(|part| has_prefix(&args[part.clone()], OPAQUE_VALUE));
        return if opaque {
            FilterArgs::Drop
        } else {
            FilterArgs::Keep
        };
    };
    match capped_radius(&args[(*radius).clone()]) {
        Some(capped) => FilterArgs::Replace(format!(
            "{}{capped}{}",
            &args[..radius.start],
            &args[radius.end..]
        )),
        None => FilterArgs::Keep,
    }
}

/// The end of the declaration value starting at `from`: the next top-level `;`, `{` or `}`.
pub(super) fn css_value_end(css: &str, from: usize) -> usize {
    let bytes = css.as_bytes();
    let (mut depth, mut i) = (0usize, from);
    while i < bytes.len() {
        if let Some(next) = skip_css_non_code(css, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'{' | b'}' | b';' if depth == 0 => return i,
            b'(' | b'[' => depth += 1,
            b')' | b']' if depth > 0 => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    css.len()
}

/// `text` with every comment read as a space, as Chrome tokenizes it.
pub(super) fn css_without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        match skip_css_non_code(text, i) {
            Some(next) => {
                out.push_str(if text.as_bytes()[i] == b'/' {
                    " "
                } else {
                    &text[i..next]
                });
                i = next;
            }
            None => {
                let len = text[i..].chars().next().map_or(1, char::len_utf8);
                out.push_str(&text[i..i + len]);
                i += len;
            }
        }
    }
    out
}

/// A bare `var(--shadow…)` reference, which a budgeted `--shadow*` custom property fills.
pub(super) fn shadow_token_reference(text: &str) -> bool {
    if !has_prefix(text, &["var("]) || !text.ends_with(')') {
        return false;
    }
    let name = trim_css(&text[4..text.len() - 1]);
    name.bytes().all(filter_name_byte) && name.to_ascii_lowercase().starts_with(SHADOW_TOKEN_PREFIX)
}

/// One shadow layer within the budget: `None` to drop it, else the layer, its blur and spread
/// capped (the layer unchanged when it already fits).
pub(super) fn budget_shadow_layer(layer: &str, allow_token_reference: bool, has_spread: bool) -> Option<String> {
    let clean = css_without_comments(layer);
    let parts = css_components(&clean);
    let text = |part: &std::ops::Range<usize>| &clean[part.clone()];
    let lengths: Vec<_> = parts
        .iter()
        .filter(|part| PLAIN_LENGTH.is_match(text(part)) || has_prefix(text(part), MATH_LENGTH))
        .collect();
    let opaque = parts
        .iter()
        .find(|part| has_prefix(text(part), OPAQUE_VALUE));
    let Some(blur) = lengths.get(2) else {
        let keep = opaque.is_none()
            || (allow_token_reference && parts.len() == 1 && shadow_token_reference(text(&parts[0])));
        return keep.then(|| layer.to_owned());
    };
    // Substitutions may supply an unbounded blur or spread, even when used as a color.
    if opaque.is_some_and(|part| {
        part.start < blur.start
            || (has_spread && lengths.get(3).is_none_or(|length| part.start < length.start))
    }) {
        return None;
    }
    Some(cap_shadow_lengths(layer, &clean, &lengths))
}

/// `clean` with the blur (third length) and spread (fourth) capped, or `layer` when both fit.
pub(super) fn cap_shadow_lengths(layer: &str, clean: &str, lengths: &[&std::ops::Range<usize>]) -> String {
    let blur = lengths[2];
    let capped_blur = capped_radius(&clean[blur.clone()]);
    let spread = lengths.get(3);
    let capped_spread =
        spread.and_then(|s| capped_length(&clean[(*s).clone()], SHADOW_SPREAD_MAX_PX));
    if capped_blur.is_none() && capped_spread.is_none() {
        return layer.to_owned();
    }
    let mut out = String::from(&clean[..blur.start]);
    out.push_str(capped_blur.as_deref().unwrap_or(&clean[blur.clone()]));
    match spread {
        Some(spread) => {
            out.push_str(&clean[blur.end..spread.start]);
            out.push_str(
                capped_spread
                    .as_deref()
                    .unwrap_or(&clean[(*spread).clone()]),
            );
            out.push_str(&clean[spread.end..]);
        }
        None => out.push_str(&clean[blur.end..]),
    }
    out
}

/// A shadow declaration value within the budget (see [`SHADOW_SPREAD_MAX_PX`]); the value
/// unchanged when it already is.
pub(super) fn budget_shadow_value(value: &str, token: bool, has_spread: bool) -> String {
    let bytes = value.as_bytes();
    let (mut layers, mut depth, mut start, mut end, mut i) =
        (Vec::new(), 0usize, 0, value.len(), 0);
    while i < bytes.len() {
        if let Some(next) = skip_css_non_code(value, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'(' | b'[' => depth += 1,
            b')' | b']' if depth > 0 => depth -= 1,
            b',' if depth == 0 => {
                layers.push(&value[start..i]);
                start = i + 1;
            }
            b'!' if depth == 0 => {
                end = i;
                break;
            }
            _ => {}
        }
        i += 1;
    }
    layers.push(&value[start..end]);
    // A shadow token can expand to MAX_SHADOW_LAYERS layers, so it must occupy the entire value.
    let allow_token_reference = !token && layers.len() == 1;
    let (mut kept, mut changed) = (Vec::new(), false);
    for layer in layers {
        let budgeted = (kept.len() < MAX_SHADOW_LAYERS)
            .then(|| budget_shadow_layer(layer, allow_token_reference, has_spread))
            .flatten();
        changed |= budgeted.as_deref() != Some(layer);
        if let Some(budgeted) = budgeted {
            kept.push(trim_css(&budgeted).to_owned());
        }
    }
    if !changed {
        return value.to_owned();
    }
    let suffix = trim_css(&value[end..]);
    let space = if suffix.is_empty() { "" } else { " " };
    format!(" {}{space}{suffix}", kept.join(", "))
}

/// Spends `remaining` on the filter declarations in CSS and caps blur radii. A dropped
/// declaration or function leaves a space so its neighbours never glue into a new token.
pub(super) fn budget_css_filters(css: &str, remaining: &std::cell::Cell<usize>) -> String {
    budget_css_filters_from(css, remaining, true)
}

pub(super) fn budget_css_filters_from(
    css: &str,
    remaining: &std::cell::Cell<usize>,
    mut boundary: bool,
) -> String {
    let bytes = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(skipped) = skip_css_non_code(css, i) {
            if bytes[i] != b'/' {
                boundary = false;
            }
            out.push_str(&css[i..skipped]);
            i = skipped;
            continue;
        }
        let ch = bytes[i];
        if !filter_name_byte(ch) {
            if !css_space(ch) {
                boundary = matches!(ch, b'{' | b';' | b'}');
            }
            out.push(char::from(ch));
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && filter_name_byte(bytes[i]) {
            i += 1;
        }
        let name = css[start..i].to_ascii_lowercase();
        let at_boundary = std::mem::replace(&mut boundary, false);
        let filter = FILTER_PROPERTIES.contains(&name.as_str());
        let shadow_token = name.starts_with(SHADOW_TOKEN_PREFIX);
        if at_boundary && (filter || shadow_token || SHADOW_PROPERTIES.contains(&name.as_str())) {
            let mut colon = i;
            while colon < bytes.len() {
                if css_space(bytes[colon]) {
                    colon += 1;
                } else if bytes[colon] == b'/' && bytes.get(colon + 1) == Some(&b'*') {
                    colon = skip_css_non_code(css, colon).unwrap_or(bytes.len());
                } else {
                    break;
                }
            }
            if bytes.get(colon) == Some(&b':') && !filter {
                // The budgeted value still passes the filter scan, as any other value does.
                let end = css_value_end(css, colon + 1);
                let value = budget_shadow_value(&css[colon + 1..end], shadow_token, name != "text-shadow");
                out.push_str(&css[start..=colon]);
                out.push_str(&budget_css_filters_from(&value, remaining, false));
                i = end;
                continue;
            }
            if bytes.get(colon) == Some(&b':') {
                if remaining.get() == 0 {
                    let mut depth = 0usize;
                    while i < bytes.len() {
                        if let Some(next) = skip_css_non_code(css, i) {
                            i = next;
                            continue;
                        }
                        let c = bytes[i];
                        if depth == 0 && matches!(c, b'{' | b'}') {
                            break;
                        }
                        i += 1;
                        match c {
                            b'(' | b'[' => depth += 1,
                            b')' | b']' if depth > 0 => depth -= 1,
                            b';' if depth == 0 => break,
                            _ => {}
                        }
                    }
                    out.push(' ');
                    boundary = true;
                    continue;
                }
                remaining.set(remaining.get() - 1);
            }
        } else if matches!(name.as_str(), "blur" | "drop-shadow") && bytes.get(i) == Some(&b'(') {
            let close = css_close_paren(css, i);
            let end = (close + 1).min(bytes.len());
            match budget_filter_arguments(&name, &css[i + 1..close]) {
                FilterArgs::Keep => out.push_str(&css[start..end]),
                FilterArgs::Drop => out.push(' '),
                FilterArgs::Replace(args) => {
                    out.push_str(&css[start..=i]);
                    out.push_str(&args);
                    out.push(')');
                }
            }
            i = end;
            continue;
        }
        out.push_str(&css[start..i]);
    }
    out
}

/// The decoded value of the first `name` (lowercase) attribute in a start tag's text, as the
/// parser keeps it; `None` when absent or when that first one has no value.
pub(super) fn first_attr(tag: &str, name: &str) -> Option<String> {
    let (_, attrs, _) = scan_tag_with(tag, 0, |lower| lower == name);
    let attr = attrs
        .into_iter()
        .find(|attr| tag[attr.name.clone()].eq_ignore_ascii_case(name))?;
    let raw = &tag[attr.value];
    (!attr.separator.is_empty()).then(|| decode_char_refs(quoted_value(raw).unwrap_or(raw)))
}

/// Spend one filter budget across the stylesheets, CSS attributes and SVG filter primitives
/// of a complete document, in document order (a stylesheet before its own tag's attributes,
/// as Studio reads them).
pub(in super::super) fn limit_document_filters(html: &str) -> String {
    let declarations = std::cell::Cell::new(MAX_FILTER_DECLARATIONS);
    let primitives = std::cell::Cell::new(MAX_FILTER_PRIMITIVES);
    // The first `order` and `filterUnits` values of the current `fe*` or `<filter>` tag.
    let context = std::cell::RefCell::new((None, None));
    map_tags(
        html,
        |tag, text| {
            let primitive = FILTER_PRIMITIVES.contains(&tag);
            if primitive || tag == "filter" {
                *context.borrow_mut() = (first_attr(text, "order"), first_attr(text, "filterunits"));
            }
            if !primitive {
                return true;
            }
            // Past the budget the start tag goes; its end tag is then a stray the parser ignores.
            let left = primitives.get();
            primitives.set(left.saturating_sub(1));
            left > 0
        },
        |tag, name, separator, raw| {
            if !separator.is_empty() && (tag == "filter" || FILTER_PRIMITIVES.contains(&tag)) {
                let (order, units) = &*context.borrow();
                let value = decode_char_refs(quoted_value(raw).unwrap_or(raw));
                let lower = name.to_ascii_lowercase();
                match budget_filter_param(tag, &lower, &value, order.as_deref(), units.as_deref()) {
                    FilterArgs::Keep => {}
                    FilterArgs::Drop => return String::new(),
                    FilterArgs::Replace(capped) => return format!("{name}{separator}\"{capped}\""),
                }
            }
            let local = name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase();
            let Some(css) = (!separator.is_empty())
                .then(|| css_attribute_value(tag, &local, raw))
                .flatten()
            else {
                return format!("{name}{separator}{raw}");
            };
            // A `filter` presentation attribute is a filter declaration of its own.
            if local == "filter" {
                if declarations.get() == 0 {
                    return String::new();
                }
                declarations.set(declarations.get() - 1);
            }
            let budgeted = budget_css_filters(&css, &declarations);
            if budgeted == css {
                format!("{name}{separator}{raw}")
            } else {
                style_attr(name, separator, &budgeted)
            }
        },
        |css| Some(budget_css_filters(css, &declarations)),
    )
}
