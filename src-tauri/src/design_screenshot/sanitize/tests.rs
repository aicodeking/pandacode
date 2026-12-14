//! Sanitizer unit tests: links, character references and the filter and shadow budgets.
use super::*;

#[cfg(test)]
#[test]
fn sanitizer_removes_empty_links_and_keeps_quoted_declarations() {
    let page = sanitize_artboard(concat!(
        "<!DOCTYPE html><!-- discard -->",
        "<a href=\"\">x</a><a href='  '>y</a>",
        "<div title=\"<!-- keep -->\" data-d=\"<!DOCTYPE html>\">ok</div>"
    ))
    .unwrap();
    assert!(!page.contains("href"));
    assert!(!page.contains("discard"));
    assert!(
        page.ends_with("<div title=\"&lt;!-- keep -->\" data-d=\"&lt;!DOCTYPE html>\">ok</div>")
    );
}

#[cfg(test)]
#[test]
fn sanitizer_preserves_inert_character_references() {
    for html in [
        r#"<div class="hero&#45;card">ok</div>"#,
        r#"<div id="hero&#45;card" title="A &amp; B" data-slot="hero&#45;card" aria-label="A &amp; B">ok</div>"#,
        r#"<div class="&lt;card">ok</div>"#,
    ] {
        assert!(sanitize_artboard(html).unwrap().ends_with(html));
    }
}

#[cfg(test)]
#[test]
fn filter_budget_caps_blur_radii_and_drops_opaque_drop_shadows() {
    let page = sanitize_artboard(concat!(
        "<style>a{filter: blur(10em) blur(1in) blur(calc(100px + 1vw)) blur(var(--r)) blur(1e3px) ",
        "blur(24.5px) blur(0) blur() blur(min(9px, 24px)) BLUR(99PX)}",
        "b{--s:0 0 999px red; filter: drop-shadow(var(--s)) drop-shadow(0 0 999px var(--c)) ",
        "drop-shadow(0 0 var(--r) red) drop-shadow(0 4px rgb(0 0 0)); --f: blur(999px)}</style>",
        "<p style=\"filter:blur(&#53;00px)\">x</p><a style=\"filter:blur(99px\">y</a>",
    ))
    .unwrap();
    assert!(page.contains(concat!(
        "a{filter: blur(min(10em, 24px)) blur(min(1in, 24px)) blur(min(calc(100px + 1vw), 24px)) ",
        "blur(min(var(--r), 24px)) blur(24px) blur(24px) blur(0) blur() blur(min(9px, 24px)) BLUR(24px)}",
    )), "{page}");
    assert!(
        page.contains(concat!(
            "b{--s:0 0 999px red; filter:   drop-shadow(0 0 24px var(--c))   ",
            "drop-shadow(0 4px rgb(0 0 0)); --f: blur(24px)}",
        )),
        "{page}"
    );
    assert!(
        page.contains("<p style=\"filter:blur(24px)\">x</p><a style=\"filter:blur(24px)\">y</a>"),
        "{page}"
    );
    // The output is a fixed point: a second sanitize changes nothing.
    let body = page.split_once("\">").unwrap().1;
    assert!(sanitize_artboard(body).unwrap().ends_with(body));
}

#[cfg(test)]
#[test]
fn shadow_budget_reads_comments_as_separators_and_reaches_a_fixed_point() {
    let page = sanitize_artboard(concat!(
        "<style>a{box-shadow:0/**/0/**/300px/**/200px red}b{text-shadow:0 0 1px red,/**/0 0 2px red,",
        "0 0 3px red,0 0 4px red,0 0 5px red}c{--shadow-x:0 0 var(--r)}</style>",
    ))
    .unwrap();
    // A layer that already fits keeps its text, comments included; a capped one is rebuilt.
    assert!(
        page.contains(concat!(
            "a{box-shadow: 0 0 24px 64px red}b{text-shadow: 0 0 1px red, /**/0 0 2px red, ",
            "0 0 3px red, 0 0 4px red}c{--shadow-x: }",
        )),
        "{page}"
    );
    let body = page.split_once("\">").unwrap().1;
    assert!(sanitize_artboard(body).unwrap().ends_with(body));
}

#[cfg(test)]
#[test]
fn filter_budget_keeps_the_first_declarations_and_primitives_in_document_order() {
    let declarations = format!(
        "<style>a{{filter:blur(1px){}}}</style><p style=\"backdrop-filter:blur(1px)\">x</p><svg><rect filter=\"blur(1px)\"/></svg>",
        ";-webkit-filter:blur(1px)".repeat(33)
    );
    let page = sanitize_artboard(&declarations).unwrap();
    assert_eq!(
        page.matches("filter:blur(1px)").count(),
        MAX_FILTER_DECLARATIONS,
        "{page}"
    );
    assert!(
        page.contains("<p style=\" \">x</p><svg><rect /></svg>"),
        "{page}"
    );

    let chain = format!(
        "<svg><filter id=\"f\">{}<feMerge><feMergeNode/></feMerge></filter></svg>",
        "<feGaussianBlur stdDeviation=\"40\"/>".repeat(16)
    );
    let page = sanitize_artboard(&chain).unwrap();
    assert_eq!(
        page.matches("<feGaussianBlur").count(),
        MAX_FILTER_PRIMITIVES,
        "{page}"
    );
    assert!(
        page.ends_with("<feGaussianBlur stdDeviation=\"24\"/></femerge></filter></svg>"),
        "{page}"
    );
    // Escapes, comments and nesting cannot hide a declaration from the budget.
    let hidden = format!(
        "<style>a{{filter:none{}}}.a{{.b{{}} fil\\74 er/**/:blur(1px)}}</style>",
        ";filter:none".repeat(31)
    );
    let page = sanitize_artboard(&hidden).unwrap();
    assert!(page.contains(".a{.b{}  }</style>"), "{page}");
}

#[cfg(test)]
#[test]
fn filter_budget_caps_primitive_parameters_and_filter_regions() {
    let body = |html: &str| {
        let page = sanitize_artboard(html).unwrap();
        let body = page.split_once("\">").unwrap().1.to_owned();
        // The output is a fixed point: a second sanitize changes nothing.
        assert!(sanitize_artboard(&body).unwrap().ends_with(&body), "{body}");
        body
    };
    assert_eq!(
        body(concat!(
            "<svg><filter id=\"f\" x=\"-5000%\" y=\"-1%\" width=\"10000%\" height=\"150%\" ",
            "primitiveUnits=\"objectBoundingBox\"><feMorphology RADIUS=\"400 2\"/>",
            "<feGaussianBlur stdDeviation=\"9999,3\"/>",
            "<feTurbulence baseFrequency=\"9 0.5\" numOctaves=\"255\"/>",
            "<feConvolveMatrix order=\"25\" kernelMatrix=\"1 1 1 1 1 1 1 1 1\"/>",
            "<feConvolveMatrix order=\"2\" kernelMatrix=\"1 0 0 1\"/>",
            "<feDisplacementMap scale=\"1e9\"/>",
            "<feDiffuseLighting surfaceScale=\"&#57;9\" kernelUnitLength=\"1\"/>",
            "<feGaussianBlur stdDeviation=\"abc\"/></filter></svg>",
        )),
        concat!(
            "<svg><filter id=\"f\" x=\"-50%\" y=\"-1%\" width=\"200%\" height=\"150%\" >",
            "<feMorphology RADIUS=\"3 2\"/><feGaussianBlur stdDeviation=\"24 3\"/>",
            "<feTurbulence baseFrequency=\"1 0.5\" numOctaves=\"4\"/>",
            "<feConvolveMatrix order=\"5\" />",
            "<feConvolveMatrix order=\"2\" kernelMatrix=\"1 0 0 1\"/>",
            "<feDisplacementMap scale=\"50\"/><feDiffuseLighting surfaceScale=\"10\" />",
            "<feGaussianBlur /></filter></svg>",
        )
    );
    assert_eq!(
        body(concat!(
            "<svg><filter filterUnits=\"userSpaceOnUse\" x=\"-5000\" y=\"-10\" width=\"4097px\" ",
            "height=\"1em\"></filter><filter x=\"-3\" width=\"9\" height=\"1.5\" y=\"2em\"></filter>",
            "<filter filterUnits filterUnits=\"userSpaceOnUse\" width=\"4000\"></filter></svg>",
        )),
        concat!(
            "<svg><filter filterUnits=\"userSpaceOnUse\"  y=\"-10\"  ></filter>",
            "<filter x=\"-0.5\" width=\"2\" height=\"1.5\" ></filter>",
            "<filter filterUnits filterUnits=\"userSpaceOnUse\" width=\"2\"></filter></svg>",
        )
    );
    for (text, number) in [("5.", Some(5.0)), (".5", Some(0.5)), ("+1E2", Some(100.0)), ("1e", None), (".", None), ("1x", None)] {
        assert_eq!(svg_number(text), number, "{text}");
    }
}

#[cfg(test)]
#[test]
fn end_tags_are_emitted_bare_and_never_judged_by_their_attributes() {
    // HTML ignores end-tag attributes: they are scanned past, never re-emitted, and a
    // reserved marker on one drops nothing.
    let out = sanitize_artboard(r#"<div class="a">x</div data-pandacode-tokens onclick="alert(1)">"#).unwrap();
    assert!(out.ends_with(r#"<div class="a">x</div>"#), "{out}");
    let out = sanitize_artboard("<SVG>x</SVG DATA-PANDACODE-TOKENS>").unwrap();
    assert!(out.ends_with("<SVG>x</svg>"), "{out}");
    // Markup or URLs hidden in an end tag's quoted values cannot survive either.
    let out = sanitize_artboard(r#"<p>x</p foo="<img src=https://evil.example/x>" style="color:red">"#).unwrap();
    assert!(out.ends_with("<p>x</p>"), "{out}");
    assert!(!out.contains("evil.example"), "{out}");
}

#[cfg(test)]
#[test]
fn reserved_markers_drop_only_meta_and_style_start_tags() {
    // Studio's own forged shells go entirely, body included.
    let out = sanitize_artboard(concat!(
        "<style data-pandacode-tokens>:root{--x:red}</style>",
        "<style data-pandacode-viewport>:root{--y:blue}</style>",
        "<style>body{color:#111}</style>",
    ))
    .unwrap();
    assert!(!out.contains("data-pandacode"), "{out}");
    assert!(!out.contains("--x:red") && !out.contains("--y:blue"), "{out}");
    assert!(out.contains("<style>body{color:#111}</style>"), "{out}");
    // Any other start tag keeps the element; reserved and other `data-pandacode-*`
    // attributes are stripped instead.
    let out = sanitize_artboard(concat!(
        r#"<svg data-pandacode-tokens><rect width="1" height="1"/></svg>"#,
        r#"<div data-pandacode-policy="1" data-pandacode-custom>x</div>"#,
    ))
    .unwrap();
    assert!(!out.contains("data-pandacode"), "{out}");
    assert!(out.contains(r#"<rect width="1" height="1"/></svg>"#), "{out}");
    assert!(out.contains(">x</div>"), "{out}");
}

#[cfg(test)]
#[test]
fn a_marker_end_tag_still_closes_foreign_content() {
    // `</svg data-pandacode-tokens>` is an end tag like any other: it closes the <svg>, so
    // the stylesheet after it is HTML and stays (its entity-encoded `url(` is inert raw
    // text, exactly as Studio keeps it)...
    let out = sanitize_artboard(concat!(
        "<svg></svg data-pandacode-tokens>",
        "<style>body{background:&#117;rl(https://evil.example/x)}</style>",
    ))
    .unwrap();
    assert!(out.contains("<svg></svg>"), "{out}");
    assert!(out.contains("<style>body{background:&#117;rl("), "{out}");
    // ...while the same stylesheet inside a still-open <svg> is foreign and goes entirely.
    let out = sanitize_artboard(concat!(
        "<svg data-pandacode-tokens>",
        "<style>body{background:&#117;rl(https://evil.example/x)}</style>",
        "</svg>",
    ))
    .unwrap();
    assert!(!out.contains("<style"), "{out}");
    assert!(out.contains("</svg>"), "{out}");
}
