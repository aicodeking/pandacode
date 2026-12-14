//! Document media budget and the SVG filter parameter and region caps.
use super::*;

/// Spend one budget across the CSS and markup occurrences in a complete document.
pub(in super::super) fn limit_document_media(html: &str) -> String {
    let mut remaining_pixels = 16_777_216;
    let mut remaining_font_bytes = MAX_DOC_FONT_DECODED_BYTES;
    let mut keep = |raw: &str, allow_fragment| {
        let Some(cost) = preview_url_cost(raw, allow_fragment) else {
            return false;
        };
        if cost.pixels > remaining_pixels || cost.font_bytes > remaining_font_bytes {
            return false;
        }
        remaining_pixels -= cost.pixels;
        remaining_font_bytes -= cost.font_bytes;
        true
    };
    let html = map_style_blocks(html, |block| {
        format!(
            "{}{}{}",
            &html[block.open..block.css.start],
            filter_css_urls(&html[block.css.clone()], &mut keep),
            &html[block.css.end..block.end],
        )
    });
    map_tag_attrs(&html, |tag, name, separator, raw| {
        let local = name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase();
        if let Some(css) = css_attribute_value(tag, &local, raw) {
            let filtered = filter_css_urls(&css, &mut keep);
            return if filtered == css {
                format!("{name}{separator}{raw}")
            } else {
                style_attr(name, separator, &filtered)
            };
        }
        if URL_ATTRS.contains(&local.as_str()) && !keep(raw, fragment_attr(name)) {
            return format!("{name}{separator}\"\"");
        }
        format!("{name}{separator}{raw}")
    })
}

/// Filter cost budget, matching Studio's `budgetCssFilters` (`src/design-tokens.ts`) and
/// `audit.mjs`. Nested `filter`/`backdrop-filter` layers and long SVG primitive chains can
/// stall a paint for seconds, so blur radii (`blur()` and `drop-shadow()`) are capped at
/// [`FILTER_BLUR_MAX_PX`], and a document keeps its first [`MAX_FILTER_DECLARATIONS`] filter
/// declarations (stylesheets, style attributes and `filter` presentation attributes, in
/// document order) and its first [`MAX_FILTER_PRIMITIVES`] SVG `fe*` start tags.
pub(in super::super) const FILTER_BLUR_MAX_PX: f64 = 24.0;
pub(in super::super) const MAX_FILTER_DECLARATIONS: usize = 32;
pub(in super::super) const MAX_FILTER_PRIMITIVES: usize = 16;
/// Shadow cost budget, part of the filter budget: every `box-shadow`/`-webkit-box-shadow`/
/// `text-shadow` layer has its blur capped at [`FILTER_BLUR_MAX_PX`] and its spread at
/// [`SHADOW_SPREAD_MAX_PX`], and a declaration keeps its first [`MAX_SHADOW_LAYERS`] layers. A
/// layer whose blur may come from `var()`/`env()`/`attr()`/`if()` goes, except a bare
/// `var(--shadow…)` as the whole declaration value: `--shadow*` custom properties are budgeted
/// the same way, without that exception. Matches `budgetShadowValue` in `src/design-tokens.ts`
/// and `audit.mjs`.
pub(in super::super) const SHADOW_SPREAD_MAX_PX: f64 = 64.0;
pub(in super::super) const MAX_SHADOW_LAYERS: usize = 4;
pub(super) const SHADOW_PROPERTIES: &[&str] = &["box-shadow", "-webkit-box-shadow", "text-shadow"];
pub(super) const SHADOW_TOKEN_PREFIX: &str = "--shadow";
pub(super) const MATH_LENGTH: &[&str] = &["calc(", "min(", "max(", "clamp("];
pub(super) const OPAQUE_VALUE: &[&str] = &["var(", "env(", "attr(", "if("];
pub(super) const FILTER_PROPERTIES: &[&str] = &[
    "filter",
    "backdrop-filter",
    "-webkit-filter",
    "-webkit-backdrop-filter",
];
pub(in super::super) const FILTER_PRIMITIVES: &[&str] = &[
    "feblend",
    "fecolormatrix",
    "fecomponenttransfer",
    "fecomposite",
    "feconvolvematrix",
    "fediffuselighting",
    "fedisplacementmap",
    "fedistantlight",
    "fedropshadow",
    "feflood",
    "fefunca",
    "fefuncb",
    "fefuncg",
    "fefuncr",
    "fegaussianblur",
    "feimage",
    "femerge",
    "femergenode",
    "femorphology",
    "feoffset",
    "fepointlight",
    "fespecularlighting",
    "fespotlight",
    "fetile",
    "feturbulence",
];
/// SVG filter parameter caps, part of the filter budget and matching Studio's
/// `budgetFilterParameter` (`src/design-tokens.ts`) and `audit.mjs`. The primitive budget
/// alone leaves each primitive's cost open (16 `feMorphology radius="400"` froze a WebKit
/// page for ~30 s, and a chain of 16 at radius 8 still took ~20 s; at 3, ~0.4 s), so on `fe*` elements numeric parameters are capped, `kernelUnitLength`
/// goes and a `kernelMatrix` that does not fill the capped `order` goes. `<filter>` keeps a
/// bounded region and only `primitiveUnits="userSpaceOnUse"` (bounding-box units scale every
/// parameter by the element's size). A value that does not parse goes. None of these
/// attributes is a CSS property, so `style` cannot set them.
pub(in super::super) const FILTER_STD_DEVIATION_MAX: f64 = 24.0;
pub(in super::super) const FILTER_MORPHOLOGY_RADIUS_MAX: f64 = 3.0;
pub(in super::super) const FILTER_DISPLACEMENT_SCALE_MAX: f64 = 50.0;
pub(in super::super) const FILTER_NUM_OCTAVES_MAX: f64 = 4.0;
pub(in super::super) const FILTER_CONVOLVE_ORDER_MAX: f64 = 5.0;
pub(in super::super) const FILTER_SURFACE_SCALE_MAX: f64 = 10.0;
pub(in super::super) const FILTER_BASE_FREQUENCY_MAX: f64 = 1.0;
/// `<filter>` region caps: percentages (and bounding-box fractions) keep `width`/`height` up
/// to [`FILTER_REGION_MAX_PERCENT`] and `x`/`y` from [`FILTER_REGION_MIN_PERCENT`]; a
/// `filterUnits="userSpaceOnUse"` length beyond ±[`FILTER_REGION_MAX_USER_SPACE`] goes.
pub(in super::super) const FILTER_REGION_MAX_PERCENT: f64 = 200.0;
pub(in super::super) const FILTER_REGION_MIN_PERCENT: f64 = -50.0;
pub(in super::super) const FILTER_REGION_MAX_USER_SPACE: f64 = 4096.0;
/// Capped numeric `fe*` attributes by lowercase name: (cap, fewest numbers, most numbers).
pub(super) const FILTER_PARAM_LIMITS: &[(&str, f64, usize, usize)] = &[
    ("stddeviation", FILTER_STD_DEVIATION_MAX, 1, 2),
    ("radius", FILTER_MORPHOLOGY_RADIUS_MAX, 1, 2),
    ("scale", FILTER_DISPLACEMENT_SCALE_MAX, 1, 1),
    ("numoctaves", FILTER_NUM_OCTAVES_MAX, 1, 1),
    ("order", FILTER_CONVOLVE_ORDER_MAX, 1, 2),
    ("surfacescale", FILTER_SURFACE_SCALE_MAX, 1, 1),
    ("basefrequency", FILTER_BASE_FREQUENCY_MAX, 1, 2),
];

/// An SVG `<number>` (`[+-]digits[.digits][e[+-]digits]`), or `None`.
pub(super) fn svg_number(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(i);
    i += whole;
    let mut fraction = 0;
    if bytes.get(i) == Some(&b'.') {
        fraction = digits(i + 1);
        i += 1 + fraction;
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1 + usize::from(matches!(bytes.get(i + 1), Some(b'+' | b'-')));
        let exponent = digits(i);
        if exponent == 0 {
            return None;
        }
        i += exponent;
    }
    (i == bytes.len()).then(|| text.parse().ok()).flatten()
}

/// The comma/whitespace-separated items of an SVG number list.
pub(super) fn svg_list(value: &str) -> Vec<&str> {
    value
        .split(['\t', '\n', '\x0c', '\r', ' ', ','])
        .filter(|part| !part.is_empty())
        .collect()
}

/// A list of `fewest..=most` numbers with each magnitude capped at `max`, preserving signs.
pub(super) fn capped_numbers(value: &str, max: f64, fewest: usize, most: usize) -> FilterArgs {
    let parts = svg_list(value);
    let Some(numbers) = parts.iter().map(|part| svg_number(part)).collect::<Option<Vec<_>>>()
    else {
        return FilterArgs::Drop;
    };
    if !(fewest..=most).contains(&parts.len()) {
        return FilterArgs::Drop;
    }
    if numbers.iter().all(|n| n.abs() <= max) {
        return FilterArgs::Keep;
    }
    let capped: Vec<String> = parts
        .iter()
        .zip(&numbers)
        .map(|(part, n)| if n.abs() <= max { (*part).to_owned() } else { format!("{}", n.clamp(-max, max)) })
        .collect();
    FilterArgs::Replace(capped.join(" "))
}

/// A `<filter>` `x`/`y`/`width`/`height` within the region caps (see
/// [`FILTER_REGION_MAX_PERCENT`]); `px` only in user space.
pub(super) fn filter_region_value(name: &str, value: &str, user_space: bool) -> FilterArgs {
    let trimmed = value.trim_matches(|c: char| matches!(c, '\t' | '\n' | '\x0c' | '\r' | ' '));
    let unit = if trimmed.ends_with('%') {
        "%"
    } else if trimmed.ends_with("px") {
        "px"
    } else {
        ""
    };
    let Some(n) = svg_number(&trimmed[..trimmed.len() - unit.len()]) else {
        return FilterArgs::Drop;
    };
    let size = matches!(name, "width" | "height");
    let (max, min, suffix) = match unit {
        "%" => (FILTER_REGION_MAX_PERCENT, FILTER_REGION_MIN_PERCENT, "%"),
        _ if user_space => {
            return if n.abs() > FILTER_REGION_MAX_USER_SPACE {
                FilterArgs::Drop
            } else {
                FilterArgs::Keep
            };
        }
        "px" => return FilterArgs::Drop,
        _ => (
            FILTER_REGION_MAX_PERCENT / 100.0,
            FILTER_REGION_MIN_PERCENT / 100.0,
            "",
        ),
    };
    if size && n > max {
        FilterArgs::Replace(format!("{max}{suffix}"))
    } else if !size && n < min {
        FilterArgs::Replace(format!("{min}{suffix}"))
    } else {
        FilterArgs::Keep
    }
}

/// The filter parameter caps for attribute `name` (lowercase) with decoded `value` on a
/// lowercase `tag`, given the first `order` and `filterUnits` values of that tag.
pub(super) fn budget_filter_param(
    tag: &str,
    name: &str,
    value: &str,
    order: Option<&str>,
    filter_units: Option<&str>,
) -> FilterArgs {
    if tag == "filter" {
        return match name {
            "primitiveunits" if value == "userSpaceOnUse" => FilterArgs::Keep,
            "primitiveunits" => FilterArgs::Drop,
            "x" | "y" | "width" | "height" => {
                filter_region_value(name, value, filter_units == Some("userSpaceOnUse"))
            }
            _ => FilterArgs::Keep,
        };
    }
    if !FILTER_PRIMITIVES.contains(&tag) {
        return FilterArgs::Keep;
    }
    match name {
        "kernelunitlength" => FilterArgs::Drop,
        "kernelmatrix" => {
            // The matrix must fill the order the browser will use: capped, or 3 by default.
            let order = match order.map(|o| (o, capped_numbers(o, FILTER_CONVOLVE_ORDER_MAX, 1, 2))) {
                Some((order, FilterArgs::Keep)) => order.to_owned(),
                Some((_, FilterArgs::Replace(capped))) => capped,
                _ => "3".to_owned(),
            };
            let sides: Vec<f64> = svg_list(&order).iter().filter_map(|p| svg_number(p)).collect();
            let cells = match sides[..] {
                [x] => x * x,
                [x, y] => x * y,
                _ => f64::NAN,
            };
            let parts = svg_list(value);
            if parts.iter().all(|part| svg_number(part).is_some()) && parts.len() as f64 == cells {
                FilterArgs::Keep
            } else {
                FilterArgs::Drop
            }
        }
        _ => FILTER_PARAM_LIMITS
            .iter()
            .find(|(param, ..)| *param == name)
            .map_or(FilterArgs::Keep, |&(_, max, fewest, most)| {
                capped_numbers(value, max, fewest, most)
            }),
    }
}
