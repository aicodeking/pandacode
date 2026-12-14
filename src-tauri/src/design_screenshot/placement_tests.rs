use super::*;

#[test]
fn screenshot_defaults_to_the_authored_theme() {
    for (source, expected) in [
        ("<html data-theme='dark'><body>Dark</body></html>", "dark"),
        (
            "<html data-theme='light'><body style='background: black'>Light</body></html>",
            "light",
        ),
        ("<body style='background: #475569'>Slate</body>", "dark"),
        ("<body style='background: #6b7b91'>Slate with light ink</body>", "dark"),
        ("<body data-theme='dark'>Dark</body>", "dark"),
        ("<style>:root { background: #16181c }</style>", "dark"),
        (DARK_VARIABLE_PAGE, "dark"),
        (LIGHT_TRANSLUCENT_PAGE, "light"),
        (
            "<style>html.theme { --paper: #111 } html.theme #board { background: var(--missing, var(--paper)) }</style><html class='theme'><body id='board'>Dark</body></html>",
            "dark",
        ),
        (
            "<body style='--a: var(--b); --b: var(--a); background: var(--a, #fff)'>Light</body>",
            "light",
        ),
                ("<style>html { color-scheme: dark }</style>", "dark"),
        (
            "<style>main { background: black }</style><main>Light</main>",
            "light",
        ),
    ] {
        let document = prepare_html(source, "", None).unwrap();
        assert!(
            document.contains(&format!("<html data-theme=\"{expected}\"")),
            "{source}"
        );
    }
}

#[test]
fn translucent_backgrounds_composite_over_the_root_or_white_paper() {
    for paint in [
        "#0002",
        "#00000010",
        "transparent",
        "hsla(0, 0%, 0%, .05)",
        "rgb(0 0 0 / 8%)",
        "oklch(0% 0 0 / 5%)",
        "oklab(0 0 0 / .1)",
    ] {
        let html = format!("<body style='background: {paint}'>Light</body>");
        assert!(
            prepare_html(&html, "", None)
                .unwrap()
                .contains("<html data-theme=\"light\""),
            "{paint}"
        );
    }
    for paint in [
        "#000d",
        "#000000ee",
        "rgb(0 0 0 / .9)",
        "oklch(0 0 0 / .9)",
        "oklab(0 0 0 / .9)",
    ] {
        let html = format!("<body style='background: {paint}'>Dark</body>");
        assert!(
            prepare_html(&html, "", None)
                .unwrap()
                .contains("<html data-theme=\"dark\""),
            "{paint}"
        );
    }
    let html = "<style>html { --ink: #111; --paper: var(--ink); } body { --ink: white; background: var(--paper); }</style>";
    assert!(prepare_html(html, "", None)
        .unwrap()
        .contains("<html data-theme=\"dark\""));
}

fn snapshot_options(options: CaptureOptions<'_>) -> CaptureOptions<'_> {
    let dir = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    fs::create_dir(&dir.0).unwrap();
    super::super::write_ui(&dir.0, "home", "<p>Home</p>", None).unwrap();
    fs::write(
        dir.0.join(super::super::DIR).join("canvas.json"),
        r#"{"boards":{"home.html":{"x":0,"y":0,"width":420.6,"theme":"dark"}}}"#,
    )
    .unwrap();
    capture_agent_snapshot(&dir.0, "Home", options).unwrap().3
}

#[test]
fn screenshot_defaults_to_saved_width_and_theme() {
    assert_eq!(
        snapshot_options(CaptureOptions::default()),
        CaptureOptions {
            theme: Some("dark"),
            width: Some(421)
        },
    );
}

#[test]
fn screenshot_explicit_options_override_each_saved_default() {
    assert_eq!(
        snapshot_options(CaptureOptions {
            theme: Some("light"),
            width: None
        }),
        CaptureOptions {
            theme: Some("light"),
            width: Some(421)
        },
    );
    assert_eq!(
        snapshot_options(CaptureOptions {
            theme: None,
            width: Some(800)
        }),
        CaptureOptions {
            theme: Some("dark"),
            width: Some(800)
        },
    );
}

#[test]
fn screenshot_request_and_placement_override_the_authored_theme() {
    let dir = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    fs::create_dir(&dir.0).unwrap();
    super::super::write_ui(&dir.0, "home", "<body data-theme='dark'>Home</body>", None)
        .unwrap();
    fs::write(
        dir.0.join(super::super::DIR).join("canvas.json"),
        r#"{"boards":{"home.html":{"x":0,"y":0,"theme":"light"}}}"#,
    )
    .unwrap();
    for (request, expected) in [(None, "light"), (Some("dark"), "dark")] {
        let (_, html, system, options) = capture_agent_snapshot(
            &dir.0,
            "home",
            CaptureOptions {
                theme: request,
                width: None,
            },
        )
        .unwrap();
        let document = prepare_html(&html, &system.tokens_css, options.theme).unwrap();
        for tag in ["html", "body"] {
            assert!(
                document.contains(&format!("<{tag} data-theme=\"{expected}\"")),
                "{document}"
            );
        }
    }
}
