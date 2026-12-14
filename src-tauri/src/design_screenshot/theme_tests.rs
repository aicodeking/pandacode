//! Screenshot theming tests: prefers-color-scheme, authored themes and the palette probe.
use super::*;

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_applies_light_and_dark_prefers_color_scheme() {
    let html = "<style>body { background: #fff; } @media (prefers-color-scheme: dark) { body { background: #111; } }</style>";
    for (theme, color) in [("light", 255), ("dark", 17)] {
        let (png, _) = render_artboard_png(html, "", Some(theme), Some(390)).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(pixels.get_pixel(2, 2).0, [color, color, color, 255]);
    }
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_matches_authored_theme_for_variables_and_translucent_backgrounds() {
    let tokens = "[data-theme=light] { --color-text: #171717; } [data-theme=dark] { --color-text: #f1f1f1; }";
    for (html, ink, paper) in [
        (DARK_VARIABLE_PAGE, [241, 241, 241], [17, 17, 17]),
        (LIGHT_TRANSLUCENT_PAGE, [23, 23, 23], [243, 242, 239]),
    ] {
        let (png, _) = render_artboard_png(html, tokens, None, Some(390)).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(pixels.get_pixel(2, 2).0, ink);
        let background = pixels.get_pixel(30, 30).0;
        for (actual, expected) in background.into_iter().zip(paper) {
            assert!(actual.abs_diff(expected) <= 1, "{background:?}");
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_resolves_automatic_theme_from_chromes_computed_background() {
    let markup = r#"<style>
        body { margin: 0; min-height: 100vh; color: var(--color-text); }
        .ink, .media { width: 20px; height: 20px; }
        .ink { background: currentColor; }
        .media { background: #fff; }
        @media (prefers-color-scheme: dark) { .media { background: #111; } }
    </style><body><div class="ink"></div><div class="media"></div></body>"#;
    let responsive = format!("<style>
        body {{ background: #fff; }}
        @media (min-width: 700px) {{ body {{ background: color-mix(in srgb, #0f172a 92%, black); }} }}
    </style>{markup}");
    let slate = format!("<style>body {{ background: #475569; }}</style>{markup}");
    let authored = format!("<html data-theme='light'>{responsive}</html>");
    let tokens = "[data-theme=light] { --color-text: #171717; } [data-theme=dark] { --color-text: #f1f1f1; }";
    for (html, width, theme, ink, media, paper) in [
        (&responsive, 760, None, 241, 17, [14, 21, 39]),
        (&responsive, 640, None, 23, 255, [255; 3]),
        (&responsive, 760, Some("light"), 23, 255, [14, 21, 39]),
        (&authored, 760, None, 23, 255, [14, 21, 39]),
        (&slate, 760, None, 241, 17, [71, 85, 105]),
    ] {
        let (png, _) = render_artboard_png(html, tokens, theme, Some(width)).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(pixels.width(), width);
        assert_eq!(pixels.get_pixel(2, 2).0, [ink; 3]);
        assert_eq!(pixels.get_pixel(2, 22).0, [media; 3]);
        let background = pixels.get_pixel(30, 30).0;
        for (actual, expected) in background.into_iter().zip(paper) {
            assert!(actual.abs_diff(expected) <= 1, "{background:?}");
        }
    }
}

#[cfg(test)]
#[test]
fn screenshot_palette_resolves_theme_text_tokens_with_studio_fallbacks() {
    let tokens = r#"
        :root { --ink: #eee; }
        [data-theme="light"] { --color-text: var(--ink); }
        [data-theme='dark'] { --color-text: var(--ink); --ink: #161616; }
    "#;
    let surface = [0.08; 3];
    assert_eq!(
        ThemePalette::from_tokens("").for_background(surface),
        "dark"
    );
    assert_eq!(
        ThemePalette::from_tokens(tokens).for_background(surface),
        "light"
    );
    let document = prepare_html("<input>", tokens, Some("dark")).unwrap();
    assert!(document.contains(":root{color-scheme:dark !important;}"));
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_renders_dark_and_light_native_inputs_in_the_sandbox() {
    let html = r#"<style>
        body { margin:0; }
        input { display:block; box-sizing:border-box; width:120px; height:40px; border:0; }
    </style><input>"#;
    for (theme, dark) in [("light", false), ("dark", true)] {
        let (png, _) = render_artboard_png(html, "", Some(theme), Some(390)).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(pixels.dimensions(), (390, 40));
        let input = pixels.get_pixel(10, 15).0;
        assert_eq!(input[0] < 128, dark, "{theme}: {input:?}");
    }
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_themes_a_dominant_dark_main_using_the_design_palette() {
    let html = r#"<style>
        body { margin:0; color:var(--color-text); }
        main { height:80px; background:#161616; }
        section { height:30px; background:white; }
        b { display:block; width:20px; height:20px; background:currentColor; }
    </style><main><b></b></main><section></section>"#;
    for (light, dark, ink) in [("#222", "#eee", 238), ("#fff", "#777", 255)] {
        let tokens = format!(
            "[data-theme=light]{{--color-text:{light}}}[data-theme=dark]{{--color-text:{dark}}}"
        );
        let (png, _) = render_artboard_png(html, &tokens, None, Some(390)).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(pixels.dimensions(), (390, 110));
        assert_eq!(pixels.get_pixel(2, 2).0, [ink; 3]);
        assert_eq!(pixels.get_pixel(30, 30).0, [22; 3]);
    }
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_auto_theme_descends_through_transparent_wrappers() {
    let html = r#"<style>
        body { margin:0; color:var(--color-text); }
        b { display:block; width:20px; height:20px; background:currentColor; }
    </style><div id="app"><main style="background:#475569;height:80px"><b></b></main></div><footer style="height:200px"></footer>"#;
    let tokens = "[data-theme=light]{--color-text:#171717}[data-theme=dark]{--color-text:#f1f1f1}";
    let (png, _) = render_artboard_png(html, tokens, None, Some(390)).unwrap();
    let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
    assert_eq!(pixels.get_pixel(2, 2).0, [241; 3]);
    assert_eq!(pixels.get_pixel(30, 30).0, [71, 85, 105]);
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_auto_theme_finds_dominant_wrapper_over_opaque_body() {
    let html = r#"<style>
        body { background:white; margin:0; color:var(--color-text); }
        b { display:block; width:20px; height:20px; background:currentColor; }
    </style><div id="app"><main style="background:#475569;height:80px"><b></b></main></div>"#;
    let tokens = "[data-theme=light]{--color-text:#171717}[data-theme=dark]{--color-text:#f1f1f1}";
    let (png, _) = render_artboard_png(html, tokens, None, Some(390)).unwrap();
    let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
    assert_eq!(pixels.get_pixel(2, 2).0, [241; 3]);
    assert_eq!(pixels.get_pixel(30, 30).0, [71, 85, 105]);
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_auto_theme_matches_the_shared_wrapper_probe() {
    let group = format!("<div>{}</div>", "<div class=narrow></div>".repeat(16));
    let main = "<main><b></b></main>";
    let cases = [
        format!(
            "{}{}{main}{}",
            group.repeat(4),
            "<div>".repeat(6),
            "</div>".repeat(6),
        ),
        format!("<div style='display:contents'>{main}</div>"),
        "<body class=painted><section><b></b></section><section></section></body>".to_owned(),
        "<body class=painted><article><b></b></article></body>".to_owned(),
    ];
    let styles = r#"<style>
        body { margin:0; color:var(--color-text); }
        body.painted { background:white; height:200px; }
        .narrow { width:10px; height:1px; }
        main { height:80px; background:#161616; }
        section { height:35%; background:#161616; }
        article { height:100%; background:#161616; }
        b { display:block; width:20px; height:20px; background:currentColor; }
    </style>"#;
    let tokens = "[data-theme=light]{--color-text:#171717}[data-theme=dark]{--color-text:#f1f1f1}";
    for (index, content) in cases.into_iter().enumerate() {
        let (png, _) =
            render_artboard_png(&format!("{styles}{content}"), tokens, None, Some(390)).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        let y = if index == 0 { 64 } else { 0 };
        assert_eq!(pixels.get_pixel(2, y + 2).0, [241; 3], "case {index}");
        assert_eq!(pixels.get_pixel(30, y + 30).0, [22; 3], "case {index}");
    }
}

#[cfg(test)]
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn screenshot_explicit_light_overrides_inline_color_scheme_on_inputs() {
    let html = r#"<html style="color-scheme:dark"><style>
        body { margin:0; }
        input { display:block; width:120px; height:40px; border:0; }
    </style><body style="color-scheme:dark"><input style="color-scheme:dark"></body></html>"#;
    let (png, _) = render_artboard_png(html, "", Some("light"), Some(390)).unwrap();
    let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
    let input = pixels.get_pixel(10, 15).0;
    assert!(input[0] >= 128, "{input:?}");
}

#[cfg(test)]
#[test]
fn sanitizer_removes_bare_href() {
    assert_eq!(
        sanitize::sanitize_tag_attrs("<a href>Link</a>"),
        "<a>Link</a>"
    );
}
