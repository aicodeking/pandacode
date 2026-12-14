use super::*;

#[test]
fn char_refs_decode_once_like_an_attribute_value() {
    for (raw, decoded) in [
        ("&quot;Inter&quot;", "\"Inter\""),
        ("&apos;a&apos; &#39;b&#39;", "'a' 'b'"),
        ("&lt;&gt;&amp;", "<>&"),
        ("&QUOT;&AMP;", "\"&"),
        ("&#117;rl &#117rl &#x75;rl &#X75rl", "url url url url"),
        ("&#x5c;75rl", "\\75rl"),
        ("&#0000000117;", "u"),
        ("&amp;#117;", "&#117;"),
        (
            "&#0; &#xD800; &#x110000; &#99999999999;",
            "\u{fffd} \u{fffd} \u{fffd} \u{fffd}",
        ),
        ("&#150;&#x80;", "\u{2013}\u{20ac}"),
        (
            "&ampx &amp= &amp &apos &lpar; &# &#x;",
            "&ampx &amp= & &apos &lpar; &# &#x;",
        ),
        ("a&quot", "a\""),
    ] {
        assert_eq!(decode_char_refs(raw), decoded, "{raw}");
    }
}

#[test]
fn inline_styles_decode_once_and_keep_quoted_fonts() {
    let html = r#"<p style="font-family: &quot;Inter&quot;, sans-serif; color: red">x</p>"#;
    let once = sanitize_artboard(html).unwrap();
    assert!(
        once.contains(r#"style='font-family: "Inter", sans-serif; color: red'"#),
        "{once}"
    );
    // A second run over the output changes nothing: decode and re-escape round-trip.
    let body = once.strip_prefix(&format!("<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{PREVIEW_CSP}\">")).unwrap();
    assert_eq!(sanitize_pass(body), body);
    // Mixed quotes fall back to `&quot;`, which decodes back to the same CSS.
    let mixed =
        sanitize_artboard(r#"<p style="font-family: &quot;A&quot;; content: 'b'">x</p>"#).unwrap();
    assert!(
        mixed.contains(r#"style="font-family: &quot;A&quot;; content: 'b'""#),
        "{mixed}"
    );
}

#[test]
fn encoded_inline_style_loaders_are_stripped() {
    for html in [
        r#"<p style="background:&#117;rl(https://evil.example/x)">x</p>"#,
        r#"<p style="background:&#x5c;75rl(https://evil.example/x)">x</p>"#,
        r#"<p style="background:&#X75rl(https://evil.example/x)">x</p>"#,
        r#"<p style='background:u&#114;l(https://evil.example/x)'>x</p>"#,
        r#"<p style=background:&#117;rl(https://evil.example/x)>x</p>"#,
        r#"<p style="background:\75rl(https://evil.example/x)">x</p>"#,
        r#"<p style="background-image:image-set(&quot;https://evil.example/x&quot; 1x)">x</p>"#,
        r#"<p style="&#64;import 'https://evil.example/x';">x</p>"#,
    ] {
        let out = sanitize_artboard(html).unwrap();
        let decoded = decode_char_refs(&out);
        assert!(!decoded.contains("evil.example/x)"), "{html}: {out}");
        assert!(
            !decode_css_escapes(&decoded)
                .to_ascii_lowercase()
                .contains("url(http"),
            "{html}: {out}"
        );
        assert!(!decoded.contains("@import"), "{html}: {out}");
    }
    // Double encoding decodes once to literal text, which CSS never reads as `url(`.
    let out =
        sanitize_artboard(r#"<p style="background:&amp;#117;rl(https://evil.example/x)">x</p>"#)
            .unwrap();
    assert!(out.contains("&amp;#117;rl("), "{out}");
    assert!(!decode_char_refs(&out).contains("url("), "{out}");
}

#[test]
fn set_style_round_trips_through_the_preview() {
    let html = r#"<body><p id="t">Hi</p><p style="background:&#117;rl(https://evil.example/x)">a</p><p style="background:&#x5c;75rl(https://evil.example/x)">b</p></body>"#;
    let patched = super::super::patch_html(
        html,
        vec![super::super::PatchOperation {
            action: "set_style".into(),
            find: None,
            selector: Some("#t".into()),
            value: r#"font-family: "Inter", sans-serif"#.into(),
            replace_all: false,
        }],
    )
    .unwrap();
    assert!(patched.contains("&quot;Inter&quot;"), "{patched}");
    let out = prepare_html(&patched, "", None).unwrap();
    assert!(
        out.contains(r#"style='font-family:"Inter", sans-serif'"#),
        "{out}"
    );
    assert!(!out.contains("evil.example"), "{out}");
    assert!(!decode_char_refs(&out).contains("url("), "{out}");
}

#[test]
fn css_ranges_and_visible_prose_survive_offline_sanitization() {
    let css = "@media (width < 600px) { .a { color: red; } } @media (width > 900px) { .b { color: blue; } } @container (200px <= width <= 400px) { .a { color: green; } } @container (width >= 300px) { .b { color: gold; } }";
    let prose = "<p>Use url(icon.png) in the CSS rule. Write src=icon.png in HTML.</p>";
    let html = format!(
        r#"<head><style>{css}.a {{ background: url(https://evil.example/x.png); }}</style></head><body>{prose}<p style="background:url(https://evil.example/x.png)">safe</p></body>"#
    );
    for output in [
        sanitize_artboard(&html).unwrap(),
        prepare_html(&html, "", None).unwrap(),
    ] {
        assert!(output.contains(css), "{output}");
        assert!(output.contains(prose), "{output}");
        assert!(!output.contains("evil.example"), "{output}");
    }
}

#[test]
fn css_quoted_loader_names_and_compact_ranges_survive() {
    let copy = r#".note::after{content:"Read url(example) here, then \"image(x)\"";}.note::before{content:'It\'s @import and cross-fade(example)'}"#;
    let query = "@media (width<600px){.note{color:red}}";
    let loaders = r#"@import "https://evil.example/import";.test{mask:url(https://evil.example/mask);background:image-set("https://evil.example/image" 1x);filter:element(#x);color:blue}"#;
    let html = format!("<style>{copy}{query}{loaders}</style>");
    for out in [
        sanitize_artboard(&html).unwrap(),
        prepare_html(&html, "", None).unwrap(),
    ] {
        assert!(out.contains(copy) && out.contains(query), "{out}");
        assert!(
            !out.contains("evil.example/import") && !out.contains("evil.example/mask"),
            "{out}"
        );
        assert!(
            !out.contains("image-set(") && !out.contains("element(#x)"),
            "{out}"
        );
        assert!(out.contains("color:blue"), "{out}");
    }
}

#[test]
fn css_markup_escapes_stay_inside_the_stylesheet() {
    let html = r#"<textarea><style>Use url(icon.png) here.</style></textarea><style>p::before{content:"<!-- -->"}.safe{color:red}</style>"#;
    let output = sanitize_artboard(html).unwrap();
    assert!(
        output.contains("<textarea><style>Use url(icon.png) here.</style></textarea>"),
        "{output}"
    );
    assert!(output.contains(r#"content:"\3c !-- --\3e ""#), "{output}");
    assert!(output.contains(".safe{color:red}"), "{output}");
}

#[test]
fn attribute_filters_touch_tags_only() {
    let out = prepare_html("<p>online=yes</p>", "", None).unwrap();
    assert!(out.contains("<p>online=yes</p>"), "{out}");
    let out = prepare_html(r#"<div onclick="alert(1)">online=yes</div>"#, "", None).unwrap();
    assert!(!out.contains("onclick"), "{out}");
    assert!(out.contains(">online=yes</div>"), "{out}");
    // Text keeps references and backslashes a value would lose.
    let out = prepare_html(r"<p>a=&amp;b c=d\e</p>", "", None).unwrap();
    assert!(out.contains(r"<p>a=&amp;b c=d\e</p>"), "{out}");
}

#[test]
fn tag_scan_follows_the_html_tokenizer() {
    for (html, expected) in [
        // A quote that does not follow `=` opens nothing: the tag runs on to `onclick`.
        (
            r#"<div a"b c="x>y" onclick=z>t</div>"#,
            r#"<div a"b c="x>y" >t</div>"#,
        ),
        (r#"<a/onclick=1>t</a>"#, r#"<a/>t</a>"#),
        (r#"<b x= =" onclick=1 ">t</b>"#, r#"<b x= ="  ">t</b>"#),
        (
            r#"<b ONCLICK=1 title='a=b'>t</b>"#,
            r#"<b  title='a=b'>t</b>"#,
        ),
        // A tag whose name swallowed a quote has no attributes to the browser either.
        (r#"<img"onerror=1>"#, r#"<img"onerror=1>"#),
        // Stylesheet text is CSS: a quoted `</style>` there is not hidden in a value.
        (
            r#"<style>a{content:"<b onclick=1 x='"}</style><i onclick=2>'"#,
            r#"<style>a{content:"<b onclick=1 x='"}</style><i >'"#,
        ),
        // End tags are emitted bare (their attributes are ignored); bogus comments stay as written.
        (r#"<b>t</b onclick=1>"#, r#"<b>t</b>"#),
        (r#"<?x onclick=1>t"#, r#"<?x onclick=1>t"#),
    ] {
        assert_eq!(sanitize_tag_attrs(html), expected, "{html}");
    }
}

#[test]
fn markup_hidden_in_quoted_values_cannot_open_tags() {
    // Inside <textarea> the browser reads `<b x="` as text, ends the element at the
    // quoted `</textarea>` and parses the `<img>` after it as a real tag.
    let html = r#"<textarea><b x="</textarea><img src=x onerror=alert(1) style=background:&#117;rl(https://evil.example/x)>">"#;
    let out = sanitize_artboard(html).unwrap();
    assert!(!out.contains("</textarea><img"), "{out}");
    assert!(!out.contains("<img"), "{out}");
    let out = sanitize_tag_attrs(r#"<b>t</b x="<img onerror=1>">"#);
    assert_eq!(out, r#"<b>t</b>"#);
    // Text attributes keep the character the escape stands for.
    let out = sanitize_artboard(r#"<p title="a<b">t</p>"#).unwrap();
    assert!(out.contains(r#"title="a&lt;b""#), "{out}");
}

#[test]
fn unquote_attr_value_strips_only_matching_outer_quotes() {
    assert_eq!(unquote_attr_value("\"a b\""), "a b");
    assert_eq!(unquote_attr_value("'a b'"), "a b");
    assert_eq!(unquote_attr_value("\"\""), "");
    assert_eq!(unquote_attr_value("bare"), "bare");
    for raw in ["", "\"", "'", "\"é", "'é", "\"a'", "'a\"", "é\""] {
        assert_eq!(unquote_attr_value(raw), raw, "{raw:?}");
    }
}

#[test]
fn prepare_html_survives_malformed_quoted_shell_and_style_attributes() {
    for html in [
        r#"<body "class=" x><p>hi</p></body>"#,
        r#"<html "data-a=" x><body><p>hi</p></body></html>"#,
        r#"<head><style "media="é>a{color:red}</style></head><body><p>hi</p></body>"#,
        r#"<body class="é>hi</body>"#,
        r#"<body class='é>hi</body>"#,
        r#"<html lang="é><body>hi</body></html>"#,
        r#"<head><style media='é>a{}</style></head><body>hi</body>"#,
        r#"<head><style media="é'>a{}</style></head><body>hi</body>"#,
        r#"<head><style media=">a{}</style></head><body>hi</body>"#,
    ] {
        let out =
            prepare_html(html, "", Some("dark")).unwrap_or_else(|error| panic!("{html}: {error}"));
        assert!(out.contains("data-theme=\"dark\""), "{html}: {out}");
        assert!(out.contains("hi") || out.contains("<body"), "{html}: {out}");
    }
}
#[test]
fn prepare_html_shell_attributes_split_only_on_html_whitespace() {
    for html in [
        "<body aria-x=a\u{a0}style=background:&#117;rl(http://attacker.example/x)><p>hi</p></body>",
        "<body aria-x=a\u{000b}style=background:&#117;rl(http://attacker.example/x)><p>hi</p></body>",
        r#"<html style="background:&#117;rl(http://attacker.example/x)"><body><p>hi</p></body></html>"#,
        r#"<body style="color:red;background:&#117;rl(http://attacker.example/x)"><p>hi</p></body>"#,
        "<head><style media=a\u{a0}x=&#117;rl(http://attacker.example/x)>p{}</style></head><body><p>hi</p></body>",
    ] {
        let out = prepare_html(html, "", None).unwrap_or_else(|error| panic!("{html}: {error}"));
        assert!(
            !out.contains("url(") && !out.contains("attacker.example"),
            "{html:?}: {out}"
        );
        let nodes = audit::elements(&out);
        for tag in ["html", "body"] {
            let node = nodes.iter().find(|n| n.tag == tag).expect("shell tag");
            let style = audit::attr(&node.attrs, "style").unwrap_or_default();
            assert!(!style.contains("url("), "{html:?}: {out}");
        }
        assert!(out.contains("<p>hi</p>"), "{html:?}: {out}");
    }
    // The no-break space stays inside the one aria value; no `style` is split out of it.
    let out = prepare_html(
        "<body aria-x=a\u{a0}style=color:red><p>hi</p></body>",
        "",
        None,
    )
    .unwrap();
    let nodes = audit::elements(&out);
    let body = nodes.iter().find(|n| n.tag == "body").unwrap();
    assert_eq!(audit::attr(&body.attrs, "style"), None, "{out}");
    assert!(
        out.contains("<body aria-x=\"a\u{a0}style=color:red\">"),
        "{out}"
    );
    // Safe decoded styles survive the second CSS pass unchanged.
    let out = prepare_html(
        r#"<body style="font-family:&quot;Inter&quot;"><p>hi</p></body>"#,
        "",
        None,
    )
    .unwrap();
    assert!(
        out.contains(r#"<body style="font-family:&quot;Inter&quot;">"#),
        "{out}"
    );
}

#[test]
fn prepare_html_omits_malformed_prefixed_shell_attributes() {
    let html = concat!(
        r#"<html data-mode="dark" data-x"y=1 data-z"w=2 aria-a<b="bad" data-="empty" DATA-GRID_2="ok">"#,
        r#"<body aria-label="Hero" data-foo'bar=1 data-baz'qux=2 aria-="empty" data-ok-1="yes"><p>Hi</p></body>"#,
        r#"</html>"#,
    );
    let out = prepare_html(html, "", Some("light")).unwrap();
    let html_tag = &out[out.find("<html").unwrap()..out.find("<head>").unwrap()];
    let body_start = out.find("<body").unwrap();
    let body_tag = &out[body_start..body_start + out[body_start..].find('>').unwrap() + 1];

    assert!(html_tag.contains(r#"data-mode="dark""#), "{html_tag}");
    assert!(html_tag.contains(r#"data-grid_2="ok""#), "{html_tag}");
    assert!(!html_tag.contains("data-x"), "{html_tag}");
    assert!(!html_tag.contains("data-z"), "{html_tag}");
    assert!(!html_tag.contains("aria-a"), "{html_tag}");
    assert!(!html_tag.contains("data-="), "{html_tag}");

    assert!(body_tag.contains(r#"aria-label="Hero""#), "{body_tag}");
    assert!(body_tag.contains(r#"data-ok-1="yes""#), "{body_tag}");
    assert!(!body_tag.contains("data-foo"), "{body_tag}");
    assert!(!body_tag.contains("data-baz"), "{body_tag}");
    assert!(!body_tag.contains("aria-="), "{body_tag}");
}

#[cfg(unix)]
#[test]
fn capture_teardown_waits_for_helpers_and_surfaces_a_deadline() {
    use std::{io::BufRead, os::unix::process::CommandExt, process::Stdio};

    // Let the leader exit upon TERM while a helper still handles shutdown.
    // The helper ignores TERM and releases its own child before it exits.
    let mut child = Command::new("/bin/sh")
        .args([
            "-c",
            r#"
            trap 'exit 0' TERM
            (
                trap '' TERM
                printf 'ready\n'
                sleep .12
            ) &
            wait
        "#,
        ])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    let mut process = ChromeProcess(child, false);
    assert_eq!(ready.trim(), "ready");

    process.signal_group(libc::SIGTERM).unwrap();
    let error = process
        .require_group_exit(Duration::from_millis(20))
        .unwrap_err();
    assert!(error.contains("timed out waiting for process group"));
    let pgid = process.0.id() as libc::pid_t;
    assert_eq!(process.finish(Ok(vec![1])).unwrap(), vec![1]);
    assert_eq!(unsafe { libc::kill(-pgid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[test]
fn screenshot_preparation_and_audit_use_the_captured_revision() {
    let dir = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    fs::create_dir(&dir.0).unwrap();
    let name = "snapshot.html";
    let original = "<p style='color:#abc123'>Original</p>";
    super::super::write_ui(&dir.0, name, original, None).unwrap();
    let (html, system) = capture_snapshot(&dir.0, name).unwrap();

    let updated = "<p>Updated</p>";
    super::super::write_ui(&dir.0, name, updated, None).unwrap();
    let mut tokens = system.tokens.clone();
    tokens
        .colors
        .light
        .insert("snapshot".into(), "#282828".into());
    super::super::system_save(&dir.0, tokens, "Updated rules").unwrap();

    let prepared = prepare_html(&html, &system.tokens_css, None).unwrap();
    let summary = super::super::audit_summary(name, &html, &system.tokens);
    assert!(prepared.contains("Original"));
    assert!(!prepared.contains("--color-snapshot"));
    assert_eq!(summary["hardcodedColors"], 1);
    let (html, system) = capture_snapshot(&dir.0, name).unwrap();
    let prepared = prepare_html(&html, &system.tokens_css, None).unwrap();
    let summary = super::super::audit_summary(name, &html, &system.tokens);
    assert!(prepared.contains("Updated"));
    assert!(prepared.contains("--color-snapshot"));
    assert_eq!(summary["hardcodedColors"], 0);
}

fn proc_stat(group: i32, state: &str, rss: &str) -> Vec<u8> {
    format!("123 (chrome) {state} 1 {group} {} {rss}", "0 ".repeat(18)).into_bytes()
}

#[test]
fn proc_rss_tolerates_exited_processes_when_a_live_group_member_is_found() {
    let exited = Err(std::io::ErrorKind::NotFound.into());
    let chrome = Ok(proc_stat(42, "S", "20"));
    assert_eq!(
        aggregate_proc_group_rss([exited, chrome], 42, 4096),
        Some(81920)
    );
}

#[test]
fn proc_rss_fails_closed_for_unreadable_or_corrupt_entries() {
    for invalid in [
        Err(std::io::ErrorKind::PermissionDenied.into()),
        Ok(b"corrupt stat".to_vec()),
        Ok(proc_stat(42, "S", "invalid")),
    ] {
        let chrome = Ok(proc_stat(42, "S", "20"));
        assert_eq!(aggregate_proc_group_rss([chrome, invalid], 42, 4096), None);
    }
}

#[test]
fn proc_rss_requires_a_live_group_member() {
    let unrelated = Ok(proc_stat(41, "S", "20"));
    let zombie = Ok(proc_stat(42, "Z", "0"));
    assert_eq!(
        aggregate_proc_group_rss([unrelated, zombie], 42, 4096),
        None
    );
}

#[test]
fn round9_chrome_memory_flags() {
    for flag in [
        "--renderer-process-limit=1",
        "--disable-dev-shm-usage",
        "--js-flags=--max-old-space-size=256",
    ] {
        assert!(CHROME_FLAGS.contains(&flag));
    }
}
#[cfg(unix)]
#[test]
fn round10_process_group_rss_requires_a_valid_sample_within_budget() {
    assert_eq!(
        enforce_process_group_rss_sample(None, MAX_CHROME_RSS_BYTES).unwrap_err(),
        "Could not verify screenshot renderer memory usage."
    );
    assert_eq!(
        enforce_process_group_rss_sample(Some(MAX_CHROME_RSS_BYTES + 1), MAX_CHROME_RSS_BYTES)
            .unwrap_err(),
        "Design screenshot exceeded memory limit."
    );
    assert!(enforce_process_group_rss_sample(Some(1024), MAX_CHROME_RSS_BYTES).is_ok());
}

#[cfg(unix)]
#[test]
fn rss_checks_are_throttled_after_the_first_sample() {
    let now = std::time::Instant::now();
    assert!(rss_check_due(None, now));
    assert!(!rss_check_due(Some(now), now));
    assert!(!rss_check_due(Some(now), now + RSS_CHECK_INTERVAL / 2));
    assert!(rss_check_due(Some(now), now + RSS_CHECK_INTERVAL));
    // A sample recorded "in the future" (clock skew) never panics and waits.
    assert!(!rss_check_due(Some(now + RSS_CHECK_INTERVAL), now));
}

#[cfg(unix)]
#[test]
fn throttled_rss_check_samples_first_then_skips_within_the_interval() {
    let group = unsafe { libc::getpgrp() };
    let mut last = None;
    // First call always samples: a 1-byte budget fails and records nothing.
    assert!(enforce_process_group_rss_throttled(group, 1, &mut last).is_err());
    assert!(last.is_none());
    enforce_process_group_rss_throttled(group, u64::MAX, &mut last).unwrap();
    assert!(last.is_some());
    // Within the interval the (impossible) budget is not sampled again.
    assert!(enforce_process_group_rss_throttled(group, 1, &mut last).is_ok());
}

#[cfg(unix)]
#[test]
fn round9_process_group_memory_budget() {
    let group = unsafe { libc::getpgrp() };
    assert!(process_group_rss_bytes(group).unwrap() > 0);
    assert_eq!(
        enforce_process_group_rss(group, 1).unwrap_err(),
        "Design screenshot exceeded memory limit."
    );
    assert!(enforce_process_group_rss(group, u64::MAX).is_ok());
}
#[test]
fn round5_preserves_body_backslashes_and_data_fonts() {
    let html = format!(
        r"<p>C:\Users\studio \(x\)</p><style>@font-face{{font-family:Demo;src:url({TTF_DATA_URL})}}</style>"
    );
    let out = prepare_html(&html, "", None).unwrap();
    assert!(out.contains(r"C:\Users\studio \(x\)"), "{out}");
    assert!(out.contains("font-src data:"), "{out}");
    assert!(out.contains(&format!("url({TTF_DATA_URL})")));
}
#[test]
fn round5_allowed_url_attributes_are_linear() {
    // An unquoted `src=#src=#…` is one value holding every later assignment. It is consumed
    // once (never rescanned per nested assignment), and the fragment grammar refuses it.
    let html = "src=#".repeat(256 * 1024 / 5 + 1);
    // Warm up the regex outside the measured work.
    neutralise_urls("src=#warmup");
    let start = std::time::Instant::now();
    assert_eq!(neutralise_urls(&html), "src=\"\"");
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "{:?}",
        start.elapsed()
    );
}
#[cfg(unix)]
#[test]
fn round5_cdp_uses_private_nul_framed_pipes() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "cat <&3 >&4"]);
    let mut channel = CaptureChannel::configure(&mut command).unwrap();
    let args: Vec<_> = command
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.iter().any(|a| a == "--remote-debugging-pipe"));
    assert!(!args
        .iter()
        .any(|a| a.starts_with("--remote-debugging-port")));
    let process = ChromeProcess::spawn(command).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    for id in [1, 2] {
        channel
            .send(&json!({"id":id,"result":{"ok":true}}), deadline)
            .unwrap();
    }
    for id in [1, 2] {
        assert_eq!(channel.receive(deadline).unwrap()["id"], id);
    }
    // A stalled renderer cannot hold either pipe past the absolute deadline.
    assert!(channel
        .receive(std::time::Instant::now() + Duration::from_millis(20))
        .unwrap_err()
        .contains("timed out"));
    channel
        .pending
        .extend(std::iter::repeat_n(b'x', MAX_CDP_MESSAGE + 1));
    assert!(channel.receive(deadline).unwrap_err().contains("12 MiB"));
    drop(process);
}
fn png(image: image::RgbaImage) -> Vec<u8> {
    let mut data = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    data.into_inner()
}
#[test]
fn windows_crt_fd_table_layout() {
    for width in [4, 8] {
        let block = windows_crt_fd_block_for_width(0x12345678, 0x87654321, width);
        assert_eq!(block.len(), 4 + 5 + 5 * width);
        assert_eq!(&block[..4], &5u32.to_le_bytes());
        assert_eq!(&block[4..9], &[0, 0, 0, 9, 9]);
        for (index, value) in [0u64, 0, 0, 0x12345678, 0x87654321].iter().enumerate() {
            let offset = 9 + index * width;
            assert_eq!(
                &block[offset..offset + width],
                &value.to_le_bytes()[..width]
            );
        }
    }
    assert_eq!(
        build_windows_crt_fd_block(1, 2),
        windows_crt_fd_block_for_width(1, 2, std::mem::size_of::<usize>())
    );
}
#[test]
fn screenshot_response_is_bounded_jpeg_with_white_alpha() {
    let response = image_response(
        &png(image::RgbaImage::from_pixel(
            8,
            8,
            image::Rgba([0, 0, 0, 0]),
        )),
        "Artboard",
        json!({}),
    )
    .unwrap();
    let content = &response["_pandacodeImage"];
    assert_eq!(content["mimeType"], "image/jpeg");
    assert!(content["text"].as_str().unwrap().len() <= 8192);
    let bytes = STANDARD.decode(content["data"].as_str().unwrap()).unwrap();
    assert!(bytes.len() <= 2 * 1024 * 1024 && bytes.starts_with(&[0xff, 0xd8, 0xff]));
    let decoded = image::load_from_memory(&bytes).unwrap().to_rgb8();
    assert_eq!(
        decoded.dimensions(),
        (8, 8),
        "JPEG preparation must never upscale screenshots"
    );
    assert!(decoded.pixels().all(|p| p.0.iter().all(|c| *c >= 250)));
    assert!(prepare_jpeg(b"not PNG").is_err());
    // Incompressible RGB forces the quality/size fallback rather than a constant-fill fast path.
    let mut state = 42u32;
    let noisy = image::RgbaImage::from_fn(2400, 1800, |_, _| {
        let channels = [0, 1, 2].map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        });
        image::Rgba([channels[0], channels[1], channels[2], 255])
    });
    let bytes = prepare_jpeg(&png(noisy)).unwrap();
    assert!(bytes.len() <= MAX_AGENT_IMAGE);
    assert!(image::load_from_memory(&bytes).unwrap().width() < 2400);
}
#[test]
fn screenshot_unterminated_urls_and_harmless_css_escapes() {
    for html in [
        r#"<div style="background-image:url(file:///a.png">keep</div>"#,
        r#"<style>p{background:url(file:///a.png</style><p>keep</p>"#,
    ] {
        let out = sanitize_artboard(html).unwrap();
        assert!(!out.contains("url(") && !out.contains("file:"), "{out}");
    }
    let out = sanitize_artboard(r#"<style>p::before{content:"\2014"}p{color:red;background:\75rl(file:///a.png)}</style><p>keep</p>"#).unwrap();
    assert!(
        out.contains("<style>") && out.contains(r#"content:"\2014""#) && out.contains("color:red"),
        "{out}"
    );
    assert!(!out.contains("url(") && !out.contains("file:"));
}
#[test]
fn round3_preparation_preserves_safe_document_attributes() {
    let html = r#"<html class="root" id="page" lang="ar" dir="rtl" data-mode="custom" data-theme="light" onload="bad()"><head></head><body class="shell" style="padding:24px" onload="bad()"><p>Kept</p></body></html>"#;
    let out = prepare_html(html, "", Some("dark")).unwrap();
    let nodes = audit::elements(&out);
    let root = nodes.iter().find(|n| n.tag == "html").unwrap();
    let body = nodes.iter().find(|n| n.tag == "body").unwrap();
    for (name, value) in [
        ("class", "root"),
        ("id", "page"),
        ("lang", "ar"),
        ("dir", "rtl"),
        ("data-mode", "custom"),
        ("data-theme", "dark"),
    ] {
        assert_eq!(
            audit::attr(&root.attrs, name).as_deref(),
            Some(value),
            "{out}"
        );
    }
    assert_eq!(audit::attr(&body.attrs, "class").as_deref(), Some("shell"));
    assert_eq!(
        audit::attr(&body.attrs, "style").as_deref(),
        Some("padding:24px")
    );
    let unsafe_html = html.replace(
        "padding:24px",
        "padding:24px;background:url(https://bad.test/image)",
    );
    let out = prepare_html(&unsafe_html, "", Some("dark")).unwrap();
    assert!(
        out.contains("padding:24px") && out.contains("class=\"shell\""),
        "{out}"
    );
    assert!(
        !out.contains("onload") && !out.contains("https:") && !out.contains("url("),
        "{out}"
    );
    assert_eq!(out.matches("data-theme=").count(), 1, "{out}");
}

#[test]
fn round4_csp_is_structural_and_shell_attributes_are_escaped() {
    let html = r#"<html title="<head>"><head><style>p{color:red}</style></head><body class="card"><p>hi</p></body></html>"#;
    let out = prepare_html(html, ":root{--text:16px}", None).unwrap();
    assert!(out.contains(r#"title="&lt;head&gt;""#), "{out}");
    let nodes = audit::elements(&out);
    let head = nodes.iter().find(|n| n.tag == "head").unwrap();
    let meta = nodes.iter().find(|n| n.tag == "meta").unwrap();
    let csp = format!(r#"<meta http-equiv="Content-Security-Policy" content="{PREVIEW_CSP}">"#);
    assert_eq!(meta.start, head.open_end, "{out}");
    assert!(meta.end <= head.close_start, "{out}");
    assert!(
        out[head.open_end..].starts_with(&format!("{csp}<style data-pandacode-tokens>")),
        "{out}"
    );
    assert_eq!(out.matches("Content-Security-Policy").count(), 1, "{out}");
    assert!(
        out.contains(r#"<body class="card"><p>hi</p></body>"#),
        "{out}"
    );
    assert!(out.contains("<style>p{color:red}</style>"), "{out}");
}

#[test]
fn round4_shell_attributes_escape_quotes_ampersands_and_tag_text() {
    let out = prepare_html(
        r#"<html title='A & B "C" <head>'><head><style>p::before{content:"<head>"}</style></head><body title='X "Y" & <body>' class="card"><p>hi</p></body></html>"#,
        "", None,
    ).unwrap();
    assert!(
        out.contains(r#"title="A &amp; B &quot;C&quot; &lt;head&gt;""#),
        "{out}"
    );
    assert!(
        out.contains(r#"title="X &quot;Y&quot; &amp; &lt;body&gt;""#),
        "{out}"
    );
    assert!(
        out.contains(r#"<style>p::before{content:"\3c head>"}</style>"#),
        "{out}"
    );
    assert_eq!(
        audit::elements(&out)
            .iter()
            .filter(|n| n.tag == "head")
            .count(),
        1,
        "{out}"
    );
    assert_eq!(out.matches("Content-Security-Policy").count(), 1, "{out}");
}

#[test]
fn screenshot_injection_matches_canvas_cascade_order() {
    let out = prepare_html("<!doctype html><html><head><style>:root{--color-bg:red}</style></head><body><p>Hi</p></body></html>", ":root{--color-bg:white}", None).unwrap();
    let head = out.find("<head>").unwrap();
    let csp = out.find("<meta http-equiv").unwrap();
    let tokens = out.find("<style data-pandacode-tokens>").unwrap();
    let author = out.find("<style>:root").unwrap();
    assert!(
        head < csp && csp < tokens && tokens < author && author < out.find("</head>").unwrap(),
        "{out}"
    );
}
#[test]
fn screenshot_render_slots_are_bounded_and_release() {
    let gate = CaptureGate::default();
    let peak = std::sync::atomic::AtomicUsize::new(0);
    let active = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let _slot = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
                let n = active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                peak.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(10));
                active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            });
        }
    });
    assert!(peak.load(std::sync::atomic::Ordering::SeqCst) <= 2);
    let _slot = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
    for flag in ["--blink-settings=scriptEnabled=false", "--disable-breakpad"] {
        assert!(CHROME_FLAGS.contains(&flag));
    }
}
#[test]
fn capture_queue_rejects_excess_work_before_preparing_html() {
    let gate = CaptureGate::default();
    let _first = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
    let _second = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
    gate.counts.lock().unwrap().pending = MAX_PENDING_CAPTURES;
    let err = render_artboard_png_with_gate(&gate, "<p>Hi</p>", "", Some("invalid"), Some(390))
        .unwrap_err();
    assert!(err.contains("busy"));
    assert_eq!(gate.counts.lock().unwrap().pending, MAX_PENDING_CAPTURES);
}

#[test]
fn capture_queue_timeout_releases_pending_count() {
    let gate = CaptureGate::default();
    let first = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
    let _second = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
    let err = gate
        .acquire_render_slot(Duration::from_millis(5))
        .err()
        .unwrap();
    assert!(err.contains("Timed out"));
    {
        let counts = gate.counts.lock().unwrap();
        assert_eq!(counts.active, MAX_ACTIVE_CAPTURES);
        assert_eq!(counts.pending, 0);
    }
    drop(first);
    let _replacement = gate.acquire_render_slot(CAPTURE_WAIT).unwrap();
    assert_eq!(gate.counts.lock().unwrap().active, MAX_ACTIVE_CAPTURES);
}

#[cfg(unix)]
#[test]
fn screenshot_directory_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir =
        TempDir(std::env::temp_dir().join(format!("pandacode-private-{}", uuid::Uuid::new_v4())));
    private_temp_dir(&dir.0).unwrap();
    assert_eq!(
        fs::metadata(&dir.0).unwrap().permissions().mode() & 0o777,
        0o700
    );
}
#[test]
fn screenshot_preparation_is_offline_and_script_free() {
    let html = r#"<!DOCTYPE html><html data-theme='light'><head><meta name='artboard-width' content='390'><script>fetch('https://bad.test')</script><style>@import 'https://bad.test/style.css';p{background:url(file:///secret)}</style></head><body onload='alert(1)'><iframe src='https://bad.test'></iframe><img src='https://bad.test/image'><h1>Kept</h1></body></html>"#;
    let out = prepare_html(html, ":root {--color-accent: #123456}", Some("dark")).unwrap();
    assert!(out.starts_with("<!doctype html><html data-theme=\"dark\"><head><meta http-equiv=\"Content-Security-Policy\""));
    assert!(out.contains(PREVIEW_CSP) && out.contains("data-theme=\"dark\""));
    assert!(out.contains("--color-accent: #123456") && out.contains("<h1>Kept</h1>"));
    for denied in [
        "<script", "bad.test", "file:", "<iframe", "@import", "onload=",
    ] {
        assert!(!out.contains(denied), "{denied}: {out}");
    }
    assert_eq!(artboard_width(html, None).unwrap(), 390);
    assert_eq!(artboard_width(html, Some(800)).unwrap(), 800);
    assert_eq!(artboard_width(html, Some(9000)).unwrap(), 3840);
}
#[test]
fn foreign_style_markup_cannot_glue_onto_resource_replacements() {
    for loader in ["-webkit-image-set(", "-webkit-cross-fade(", "image-set("] {
        let html = format!(
            r#"<svg><style><{loader} a="</style><p title="/>@import 'http://x/a.css';body{{background:url(http://x/y)}}">"#
        );
        for out in [
            sanitize_artboard(&html).unwrap(),
            prepare_html(&html, "", None).unwrap(),
        ] {
            assert!(
                !out.contains("<none") && !out.contains("<-"),
                "{loader}: {out}"
            );
            assert!(!out.contains("http:") && !out.contains("@import"), "{out}");
            assert!(!out.contains("url("), "{out}");
            for (start, _) in out.match_indices("<style") {
                let rest = &out[start..];
                let open = rest.find('>').unwrap() + 1;
                let close = rest.find("</style").unwrap();
                assert!(!rest[open..close].contains('<'), "{out}");
            }
        }
    }
}
#[test]
fn injected_css_cannot_escape_offline_policy() {
    let out = prepare_html(
        "<h1>Safe</h1>",
        "</style><script>bad()</script><style>@import 'https://evil.test';",
        None,
    )
    .unwrap();
    assert!(!out.contains("<script") && !out.contains("evil.test"));
    for attack in [
        "<style>p{background:u<html>rl(file:///secret)}</style>",
        r#"<div style="background:\75rl(file:///secret)">x</div>"#,
        "<!--<head>--><img src=//evil.test>",
        "<meta http-equiv=refresh content='0;url=https://evil.test'>",
    ] {
        let out = prepare_html(attack, "", None).unwrap();
        assert!(
            !out.contains("file:") && !out.contains("evil.test"),
            "{attack}: {out}"
        );
    }
}
#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn renders_a_real_png() {
    let (png, _) = render_artboard_png(
        "<style>body { background: #00f; } @media (width<600px) { body { background: #f00; } } @media (width > 900px) { body { background: #0f0; } }</style><h1>Studio render test</h1>",
        "",
        None,
        Some(390),
    )
    .unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    // The written document rendered: its background, not an empty blank page.
    let image = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(image.get_pixel(2, 2).0, [255, 0, 0, 255]);
}

#[test]
fn unterminated_and_quoted_blocked_tags_are_removed() {
    let refresh = r#"<meta http-equiv=refresh content="0;url=file:///etc/passwd""#;
    let attacks = [
        format!("<p>x</p>{refresh}"),
        format!("<html><head><style>p{{}}</style>{refresh}"),
        format!("<html><head>{refresh}</head><body><p>x</p></body></html>"),
        "<p>x</p><meta http-equiv=refresh content='0;url=file:///etc/passwd".to_owned(),
        r#"<meta name=">" http-equiv=refresh content="0;url=file:///etc/passwd"><p>x</p>"#
            .to_owned(),
        r#"<meta name='>' http-equiv=refresh content="0;url=file:///etc/passwd"><p>x</p>"#
            .to_owned(),
        "<p>x</p><base href=file:///etc/".to_owned(),
        "<html><head><base href=\"file:///etc/\"".to_owned(),
        "<p>x</p><link rel=stylesheet href=file:///etc/passwd".to_owned(),
        "<p>x</p><iframe src=file:///etc/passwd".to_owned(),
        "<p>x</p><IFRAME srcdoc=\"<p>a</p>\"".to_owned(),
        "<!doctype html \">\"<meta http-equiv=refresh content=0;url=file:///etc/passwd".to_owned(),
    ];
    for attack in &attacks {
        let out = prepare_html(attack, "", None).unwrap();
        for denied in ["file:", "refresh", "<base", "<link", "<iframe", "<IFRAME"] {
            assert!(!out.contains(denied), "{denied} survived {attack}: {out}");
        }
        // Only our CSP is a meta element, and the trusted shell is intact.
        assert_eq!(out.matches("<meta").count(), 1, "{attack}: {out}");
        assert!(out.ends_with("</body></html>"), "{out}");
    }
}

#[test]
fn untrusted_fragments_cannot_run_into_the_trusted_shell() {
    // An open tag or quote at the end of the head would otherwise read `</head><body …>`
    // and the body text as its attributes.
    for html in [
        r#"<html><head><style>p{color:red}</style><b title="</head><body class="x"><p>y=" style=a</p></body></html>"#,
        r#"<html><head><style>p{color:red}</style><b title="#,
        r#"<html><head><style>p{color:red}</head><body><p>z</p></body></html>"#,
        r#"<html><head><title>T</title><style media="(min-width: 1px)">p{color:red}</style><svg><style>q{}"#,
    ] {
        let out = prepare_html(html, ":root{--a:1px}", None).unwrap();
        let head = &out[..out.find("</head>").unwrap()];
        let after_csp = &head[head.find("<style data-pandacode-tokens>").unwrap()..];
        // The head is nothing but complete stylesheets we wrote.
        let stripped = STYLE_BLOCK.replace_all(after_csp, "");
        assert_eq!(stripped, "", "{html}: {out}");
        assert!(
            !after_csp.contains("<b") && !after_csp.contains("<title"),
            "{out}"
        );
        assert!(out.contains("</style></head><body>"), "{html}: {out}");
    }
    let out = prepare_html(
        r#"<html><head><style media="print">p{}</style></head><body></body></html>"#,
        "",
        None,
    )
    .unwrap();
    assert!(
        out.contains(r#"<style media="print">p{}</style></head>"#),
        "{out}"
    );
    // Token CSS cannot close its element and leave an open tag before the head ends.
    let out = prepare_html("<p>x</p>", r#":root{--a:1px}</style><b title=""#, None).unwrap();
    let head = &out[..out.find("</head>").unwrap()];
    assert!(!head.contains("<b"), "{out}");
    assert!(out.contains("</style></head><body><p>x</p>"), "{out}");
}

const PNG_DATA_URL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

// The same two-glyph TrueType font saved as SFNT, WOFF and WOFF2 by FontTools.
const TTF_DATA_URL: &str = concat!(
    "data:font/ttf;base64,",
    "AAEAAAAKAIAAAwAgT1MvMkUhQ9EAAAEoAAAAYGNtYXAADACUAAABkAAAADRnbHlmF9r7ZQAAAcwAAAAYaGVhZFlBpDgAAACsAAAA",
    "NmhoZWEFAgFqAAAA5AAAACRobXR4AhwAAAAAAYgAAAAGbG9jYQAMAAAAAAHEAAAABm1heHAABAAFAAABCAAAACBuYW1lVteWKgAA",
    "AeQAAACQcG9zdAAoAAAAAAJ0AAAAJgABAAAAAQAAfKmlTV8PPPUAAwPoAAAAAHwlsIAAAAAAfCWwgAAoAAABuAJYAAAAAwACAAAA",
    "AAAAAAEAAAMg/zgAAAH0ACgAPAG4AAEAAAAAAAAAAAAAAAAAAAABAAEAAAACAAMAAQAAAAAAAgAAAAAAAAAAAAAAAAAAAAAAAwH0",
    "AZAABQAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAPz8/PwAAAEEAQQMg/zgAAAMgAMgA",
    "AAAAAAAAAAAAAAAAAAAgAAAB9AAAACgAAAAAAAIAAAADAAAAFAADAAEAAAAUAAQAIAAAAAQABAABAAAAQf//AAAAQf///8AAAQAA",
    "AAAAAAAAAAwAAAABACgAAAG4AlgAAgAAMxMTKMjIAlj9qAAAAAgAZgABAAAAAAABAAcAAAABAAAAAAACAAcABwABAAAAAAAEAAcA",
    "AAABAAAAAAAGAAcAAAADAAEECQABAA4ADgADAAEECQACAA4AHAADAAEECQAEAA4ADgADAAEECQAGAA4ADkZpeHR1cmVSZWd1bGFy",
    "AEYAaQB4AHQAdQByAGUAUgBlAGcAdQBsAGEAcgACAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAIAAAAkAAA=",
);
const WOFF_DATA_URL: &str = concat!(
    "data:font/woff;base64,",
    "d09GRgABAAAAAAJUAAoAAAAAApwAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAABPUy8yAAABZAAAAC4AAABgRSFD0WNtYXAAAAGcAAAA",
    "KQAAADQADACUZ2x5ZgAAAdAAAAAYAAAAGBfa+2VoZWFkAAAA9AAAADYAAAA2WUGkOGhoZWEAAAEsAAAAIAAAACQFAgFqaG10eAAA",
    "AZQAAAAGAAAABgIcAABsb2NhAAAByAAAAAYAAAAGAAwAAG1heHAAAAFMAAAAFgAAACAABAAFbmFtZQAAAegAAABcAAAAkFbXlipw",
    "b3N0AAACRAAAAA8AAAAmACgAAAABAAAAAQAAfKmlTV8PPPUAAwPoAAAAAHwlsIAAAAAAfCWwgAAoAAABuAJYAAAAAwACAAAAAAAA",
    "eJxjYGRgYFb4b8HAwPiFQYPBhnEHA1AEBTACAFcBA3B4nGNgZGBgYGJgZgDRIBYaAAAA+QAKAAB4nGNgZvzCOIGBlYGFgTBgRObY",
    "AwGQcmRwZFb4b8HAwKzAcAJNvQIDAwD5rQV3AAAB9AAAACgAAHicY2BgYGJgYGAGYhEgyQimWRgUgDQLEIL4jv//Q8j/B8B8BgBS",
    "lwadAAAAAAAAAAAMAAAAAQAoAAABuAJYAAIAADMTEyjIyAJY/ah4nE3IwQ2AIBBE0Y8S0IsVWA8F0IEHNCScCCSU74IcnM1OXgbY",
    "uFH0KOzonkVsp/VvN8MrSu+yHHKfF9E5rX+76XaxlZqDD09NV8YRaRQqmYCXf8SJi/wCoHEM5HicY2BiwA9A8ioAAJ4AKQA=",
);
const WOFF2_DATA_URL: &str = concat!(
    "data:font/woff2;base64,",
    "d09GMgABAAAAAAE0AAoAAAAAApwAAADrAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAABmAANAoYNgE2AiQDBgsGAAQgBYEQByYb/wEo",
    "Hgd27LBaXIirp3j4Gvv9ubuLSjQtwWS6mCSTVog0IqFBin/6+5keAIQklf/AODo5PiQciIeh57EElqfNA00w8dzG8Aki+CTandtG",
    "OSqRKgU5gKkxmDGT+/4i9/kFAPSBhIxOWaBT0YeiCMz8cZcFgAQKAhnVgAKI3LC/O/azrjoQCG4+/9hvGf9fS/4H78NfOjdGfKcN",
    "ZAkEJ56MijHj8S0AABEVjAkkWYAEAIBaZwKEGgRIatQIUEZUx2RR6oRmzQWJunwBqk3z4uXz/cPt6cvUFRZdenbvwa1TS06de3Dj",
    "0K0kstIhAAA=",
);

#[test]
fn preview_data_urls_are_base64_images_and_fonts_only() {
    let truetype = font_url("ttf", &sfnt_fixture(b"true"));
    let otf = font_url("otf", &sfnt_fixture(b"OTTO"));
    for allowed in [
        PNG_DATA_URL,
        &format!(" DATA:IMAGE/PNG;BASE64,{} ", PNG_DATA_URL.split_once(',').unwrap().1),
        "'data:image/jpeg;base64,/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAABAAEDASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAb/xAAUEAEAAAAAAAAAAAAAAAAAAAAA/8QAFQEBAQAAAAAAAAAAAAAAAAAABgf/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oADAMBAAIRAxEAPwCLAGVxf//Z'",
        "data:image/gif;base64,R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==",
        "data:image/webp;base64,UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoBAAEAAUAmJaACdLoB+AADsAD+8ut//NgVzXPv9//S4P0uD9Lg/9KQAAA=",
        "data:image/bmp;base64,Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAADEDgAAxA4AAAAAAAAAAAAAAAD/AA==",
        "data:image/x-icon;base64,AAABAAEAAQEAAAAAIABFAAAAFgAAAIlQTkcNChoKAAAADUlIRFIAAAABAAAAAQgCAAAAkHdT3gAAAAxJREFUeJxj+M/AAAADAQEAyf6S7wAAAABJRU5ErkJggg==",
        "data:image/avif;base64,AAAAIGZ0eXBhdmlmAAAAAGF2aWZtaWYxbWlhZk1BMUIAAADrbWV0YQAAAAAAAAAhaGRscgAAAAAAAAAAcGljdAAAAAAAAAAAAAAAAAAAAAAOcGl0bQAAAAAAAQAAAB5pbG9jAAAAAEQAAAEAAQAAAAEAAAETAAAAKAAAAChpaW5mAAAAAAABAAAAGmluZmUCAAAAAAEAAGF2MDFDb2xvcgAAAABqaXBycAAAAEtpcGNvAAAAFGlzcGUAAAAAAAAAAQAAAAEAAAAQcGl4aQAAAAADCAgIAAAADGF2MUOBAAwAAAAAE2NvbHJuY2x4AAEADQAGgAAAABdpcG1hAAAAAAAAAAEAAQQBAoMEAAAAMG1kYXQSAAoIGAAGiAhoNCAyGhTHh4ZlAgggnkAAAJBLsrmsZEBiFja8FSJv",
        TTF_DATA_URL,
        &truetype,
        &otf,
        "#anchor",
        "",
    ] {
        assert!(safe_preview_url(allowed, true), "{allowed}");
    }
    for denied in [
        WOFF_DATA_URL,
        WOFF2_DATA_URL,
        "data:text/html,<p>x</p>",
        "data:text/html;base64,PHA+",
        "data:image/svg+xml,<svg></svg>",
        "data:image/svg+xml;base64,PHN2Zz4=",
        "data:image/png,rawbytes",
        "data:image/png;base64,",
        "data:image/png;base64,AA%3D",
        "data:image/png;base64,AA)url(file:///etc/passwd",
        "data:,x",
        "data:application/octet-stream;base64,AA",
        "file:///etc/passwd",
    ] {
        assert!(!safe_preview_url(denied, true), "{denied}");
    }
    let out = sanitize_artboard(
        r#"<a href="data:text/html,x">a</a><img src="data:image/svg+xml;base64,PHN2Zz4="><img src="data:image/gif;base64,R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw=="><p style="background:url(data:image/svg+xml,x)">p</p>"#,
    )
    .unwrap();
    assert!(
        !out.contains("text/html") && !out.contains("svg+xml"),
        "{out}"
    );
    assert!(
        out.contains(r#"src="data:image/gif;base64,R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==""#),
        "{out}"
    );
}

#[test]
fn raster_urls_reject_oversized_animated_and_truncated_files() {
    let png = STANDARD
        .decode(PNG_DATA_URL.split_once(',').unwrap().1)
        .unwrap();
    let mut oversized = png.clone();
    oversized[16..20].copy_from_slice(&10_000u32.to_be_bytes());
    oversized[20..24].copy_from_slice(&10_000u32.to_be_bytes());
    let mut crc = flate2::Crc::new();
    crc.update(&oversized[12..29]);
    oversized[29..33].copy_from_slice(&crc.sum().to_be_bytes());

    let mut apng = png.clone();
    let animation = b"acTL\0\0\0\x02\0\0\0\0";
    let mut crc = flate2::Crc::new();
    crc.update(animation);
    let control = [
        8u32.to_be_bytes().as_slice(),
        animation,
        &crc.sum().to_be_bytes(),
    ]
    .concat();
    apng.splice(33..33, control);

    let mut gif = STANDARD
        .decode("R0lGODdhAQABAIEAAP8AAAAAAAAAAAAAACwAAAAAAQABAAAIBAABBAQAOw==")
        .unwrap();
    let frame = gif[25..gif.len() - 1].to_vec();
    gif.splice(gif.len() - 1..gif.len() - 1, frame);

    let mut webp = STANDARD.decode("UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoBAAEAAUAmJaACdLoB+AADsAD+8ut//NgVzXPv9//S4P0uD9Lg/9KQAAA=").unwrap();
    webp.extend_from_slice(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
    let len = (webp.len() - 8) as u32;
    webp[4..8].copy_from_slice(&len.to_le_bytes());

    for (mime, bytes) in [
        ("png", oversized.as_slice()),
        ("png", apng.as_slice()),
        ("gif", gif.as_slice()),
        ("webp", webp.as_slice()),
        ("png", &png[..png.len() - 1]),
        ("png", b"not an image"),
        ("jpeg", b"\xff\xd8\xff"),
        ("gif", b"GIF89a\x01\0\x01\0"),
        ("webp", b"RIFF\0\0\0\0WEBP"),
        ("bmp", b"BM"),
        ("x-icon", b"\0\0\x01\0"),
        ("avif", b"\0\0\0\x10ftypavif\0\0\x00\x00"),
    ] {
        let uri = format!("data:image/{mime};base64,{}", STANDARD.encode(bytes));
        assert!(!safe_preview_url(&uri, true), "{mime} was accepted: {uri}");
        let result = sanitize_artboard(&format!(
            r#"<img src="{uri}"><style>p{{background:url({uri})}}</style>"#
        ))
        .unwrap();
        assert!(!result.contains(&uri), "{result}");
    }
}

#[test]
fn screenshot_pixel_budget_combines_css_and_artboard_images() {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &vec![0; 2048 * 2048],
            2048,
            2048,
            image::ExtendedColorType::L8,
        )
        .unwrap();
    let uri = format!("data:image/png;base64,{}", STANDARD.encode(png));
    let board = format!(
        r#"<style>p{{background:url({uri})}}</style><p style="mask:url({uri})"></p>{}"#,
        format!(r#"<img src="{uri}">"#).repeat(3)
    );
    let result = sanitize_artboard(&board).unwrap();
    assert_eq!(result.matches(&uri).count(), 4);
    assert_eq!(result.matches(&format!(r#"src="{uri}""#)).count(), 2);
    assert_eq!(result.matches(&format!("url({uri})")).count(), 2);

    let style = format!("<style>p{{background:url({uri})}}</style>");
    let board = format!(
        "<head>{style}</head>{}",
        format!("<img src='{uri}'>").repeat(3)
    );
    let tokens = format!(":root{{--demo:url({uri})}}");
    let screenshot = prepare_html(&board, &tokens, None).unwrap();
    assert_eq!(screenshot.matches(&uri).count(), 4);
}

#[test]
fn svg_presentation_attributes_filter_external_urls() {
    for attribute in [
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
    ] {
        let html = format!(r#"<svg {attribute}="url(https://evil.example/x.png), auto"></svg>"#);
        let sanitized = sanitize_artboard(&html).unwrap();
        assert!(
            !sanitized.contains("evil.example") && !sanitized.contains("url("),
            "{sanitized}"
        );
    }
    let html = r#"<video background="bare.png"></video><svg><rect background="url(https://evil.example/x)"></rect></svg>"#;
    let sanitized = sanitize_artboard(html).unwrap();
    assert!(
        !sanitized.contains("bare.png") && !sanitized.contains("evil.example"),
        "{sanitized}"
    );
}

#[test]
fn svg_cursor_validates_inline_images_and_spends_the_shared_pixel_budget() {
    use image::ImageEncoder;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &vec![0; 2048 * 2048],
            2048,
            2048,
            image::ExtendedColorType::L8,
        )
        .unwrap();
    let uri = format!("data:image/png;base64,{}", STANDARD.encode(png));
    let cursor = format!(r#"<svg cursor="url({uri}), auto"></svg>"#);
    let invalid = r#"<svg cursor="url(data:image/png;base64,YWJj), auto"></svg>"#;
    let images = format!(r#"<img src="{uri}">"#).repeat(4);
    let html = format!("{cursor}{invalid}{images}");
    for out in [
        sanitize_artboard(&html).unwrap(),
        prepare_html(&html, "", None).unwrap(),
    ] {
        assert!(out.contains(&cursor));
        assert!(!out.contains("YWJj"));
        assert_eq!(out.matches(&uri).count(), 4);
        assert_eq!(out.matches(&format!(r#"src="{uri}""#)).count(), 3);
    }
}

/// A scripted Chrome: replies to each command and records what the capture sent.
struct ScriptedChrome {
    sent: Vec<Value>,
    inbox: std::collections::VecDeque<Value>,
    /// The URL the frame tree reports once the screenshot was taken.
    url_after_capture: &'static str,
    captured: bool,
}
impl ScriptedChrome {
    fn new(url_after_capture: &'static str) -> Self {
        Self {
            sent: Vec::new(),
            inbox: Default::default(),
            url_after_capture,
            captured: false,
        }
    }
    fn load(&mut self, loader: &str) {
        self.inbox.push_back(json!({"method":"Page.lifecycleEvent","params":{"frameId":"F","loaderId":loader,"name":"load"},"sessionId":"S"}));
    }
}
impl CdpChannel for ScriptedChrome {
    fn send(&mut self, value: &Value, _: std::time::Instant) -> Result<()> {
        self.sent.push(value.clone());
        let id = value["id"].clone();
        let result = match value["method"].as_str().unwrap() {
            "Target.createTarget" => json!({"targetId":"T"}),
            "Target.attachToTarget" => json!({"sessionId":"S"}),
            "Page.navigate" => {
                // A stale load from the initial document must not count as ours.
                self.inbox.push_back(json!({"method":"Page.lifecycleEvent","params":{"frameId":"F","loaderId":"L0","name":"load"}}));
                self.inbox
                    .push_back(json!({"id":id,"result":{"frameId":"F","loaderId":"L1"}}));
                self.load("L1");
                return Ok(());
            }
            "Page.setDocumentContent" => {
                // Reopening the document keeps its loader; `load` follows the reply.
                self.inbox.push_back(json!({"id":id,"result":{}}));
                self.load("L1");
                return Ok(());
            }
            "Page.getFrameTree" => {
                let url = if self.captured {
                    self.url_after_capture
                } else {
                    CAPTURE_URL
                };
                json!({"frameTree":{"frame":{"id":"F","loaderId":"L1","url":url}}})
            }
            "Page.captureScreenshot" => {
                self.captured = true;
                json!({"data":STANDARD.encode(png(image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))))})
            }
            _ => json!({}),
        };
        self.inbox.push_back(json!({"id":id,"result":result}));
        Ok(())
    }
    fn receive(&mut self, _: std::time::Instant) -> Result<Value> {
        self.inbox
            .pop_front()
            .ok_or_else(|| "scripted Chrome has nothing to say".to_owned())
    }
}

#[test]
fn capture_writes_the_artboard_into_about_blank_never_a_file_url() {
    let html = prepare_html("<h1>Kept</h1>", "", None).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut protocol = CaptureProtocol::new(ScriptedChrome::new(CAPTURE_URL), deadline);
    let png = protocol.capture(&html, 390).unwrap();
    assert!(png.starts_with(b"\x89PNG"));
    let sent = &protocol.channel.sent;
    let methods: Vec<&str> = sent.iter().map(|m| m["method"].as_str().unwrap()).collect();
    for message in sent {
        assert!(!message.to_string().contains("file:"), "{message}");
    }
    for navigate in sent.iter().filter(|m| m["method"] == "Page.navigate") {
        assert_eq!(navigate["params"]["url"], CAPTURE_URL);
    }
    let write = sent
        .iter()
        .find(|m| m["method"] == "Page.setDocumentContent")
        .unwrap();
    assert_eq!(write["params"]["frameId"], "F");
    assert_eq!(write["params"]["html"], html.as_str());
    // The frame is checked once loaded, before and after the screenshot.
    let shot = methods
        .iter()
        .position(|m| *m == "Page.captureScreenshot")
        .unwrap();
    let written = methods
        .iter()
        .position(|m| *m == "Page.setDocumentContent")
        .unwrap();
    assert_eq!(methods[shot - 1], "Page.getFrameTree");
    assert_eq!(methods[shot + 1], "Page.getFrameTree");
    assert!(written < shot - 1);
}

#[test]
fn capture_blocks_the_network_before_any_document_loads() {
    let html = prepare_html("<h1>Kept</h1>", "", None).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut protocol = CaptureProtocol::new(ScriptedChrome::new(CAPTURE_URL), deadline);
    protocol.capture(&html, 390).unwrap();
    let sent = &protocol.channel.sent;
    let at = |method: &str| {
        sent.iter()
            .position(|m| m["method"] == method)
            .unwrap_or_else(|| panic!("{method} was not sent"))
    };
    let blocked = &sent[at("Network.setBlockedURLs")];
    assert_eq!(blocked["params"]["urls"], json!(["*"]));
    let offline = &sent[at("Network.emulateNetworkConditions")];
    assert_eq!(offline["params"]["offline"], true);
    for method in [
        "Network.enable",
        "Network.setBlockedURLs",
        "Network.emulateNetworkConditions",
    ] {
        assert_eq!(sent[at(method)]["sessionId"], "S", "{method}");
        assert!(at(method) < at("Page.navigate"), "{method}");
    }
    assert!(at("Network.enable") < at("Network.setBlockedURLs"));
    assert!(at("Network.emulateNetworkConditions") < at("Page.setDocumentContent"));
}

#[test]
fn chrome_lookup_skips_empty_and_relative_path_entries() {
    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let relative = format!(".pandacode-chrome-{}", uuid::Uuid::new_v4().simple());
    let folder = Folder(std::env::current_dir().unwrap().join(&relative));
    fs::create_dir(&folder.0).unwrap();
    let binary = folder.0.join("chromium");
    fs::write(&binary, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for path in [relative.clone(), format!("{relative}/."), String::new()] {
        let joined = std::env::join_paths([path.as_str()]).unwrap();
        assert_eq!(chrome_on_path(&joined), None, "{path:?}");
    }
    let joined = std::env::join_paths([PathBuf::from(&relative), folder.0.clone()]).unwrap();
    assert_eq!(chrome_on_path(&joined), None, "checkout-local absolute PATH entries are untrusted");
}

#[cfg(unix)]
#[test]
fn chrome_lookup_skips_non_executable_files() {
    use std::os::unix::fs::PermissionsExt;

    let first = TempDir(std::env::temp_dir().join(format!(
        "pandacode-chrome-noexec-{}",
        uuid::Uuid::new_v4().simple()
    )));
    let second = TempDir(std::env::temp_dir().join(format!(
        "pandacode-chrome-exec-{}",
        uuid::Uuid::new_v4().simple()
    )));
    fs::create_dir(&first.0).unwrap();
    fs::create_dir(&second.0).unwrap();

    let decoy = first.0.join("google-chrome");
    fs::write(&decoy, "").unwrap();
    fs::set_permissions(&decoy, fs::Permissions::from_mode(0o644)).unwrap();

    let only_decoy = std::env::join_paths([&first.0]).unwrap();
    assert_eq!(chrome_on_path(&only_decoy), None);
    assert_eq!(first_chrome(std::slice::from_ref(&decoy), None), None);

    let real = second.0.join("google-chrome");
    fs::write(&real, "").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();

    let joined = std::env::join_paths([&first.0, &second.0]).unwrap();
    assert_eq!(chrome_on_path(&joined), None, "temporary tools folders are untrusted");
    assert_eq!(first_chrome(&[decoy, real], None), None, "temporary fixed candidates are untrusted");
}

#[test]
fn capture_fails_when_the_frame_leaves_about_blank() {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    for url in ["file:///etc/passwd", "data:text/html,x", "about:srcdoc"] {
        let mut protocol = CaptureProtocol::new(ScriptedChrome::new(url), deadline);
        let error = protocol.capture("<p>x</p>", 390).unwrap_err();
        assert!(error.contains("isolated artboard page"), "{url}: {error}");
    }
    // A child frame elsewhere also fails the check.
    struct ChildFrame(ScriptedChrome);
    impl CdpChannel for ChildFrame {
        fn send(&mut self, value: &Value, deadline: std::time::Instant) -> Result<()> {
            self.0.send(value, deadline)
        }
        fn receive(&mut self, deadline: std::time::Instant) -> Result<Value> {
            let mut value = self.0.receive(deadline)?;
            if value["result"]["frameTree"].is_object() {
                value["result"]["frameTree"]["childFrames"] =
                    json!([{"frame":{"id":"C","url":"file:///etc/passwd"}}]);
            }
            Ok(value)
        }
    }
    let mut protocol = CaptureProtocol::new(ChildFrame(ScriptedChrome::new(CAPTURE_URL)), deadline);
    assert!(protocol
        .capture("<p>x</p>", 390)
        .unwrap_err()
        .contains("isolated artboard page"));
}
#[test]
fn round2_width_clamps_like_canvas() {
    assert_eq!(artboard_width("", Some(1)).unwrap(), 200);
    assert_eq!(artboard_width("", Some(9000)).unwrap(), 3840);
    assert_eq!(
        artboard_width("<meta name='artboard-width' content='180'>", None).unwrap(),
        200
    );
}

#[cfg(unix)]
#[test]
fn round2_captured_png_survives_helper_held_pipes_and_group_is_killed() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "sleep 30 & echo $!; exit 0"])
        .process_group(0)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let helper: i32 = line.trim().parse().unwrap();
    let pixels = png(image::RgbaImage::from_pixel(
        1,
        1,
        image::Rgba([0, 0, 0, 255]),
    ));
    let started = std::time::Instant::now();
    let captured = ChromeProcess(child, false)
        .finish(Ok(pixels.clone()))
        .unwrap();
    assert_eq!(captured, pixels);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(prepare_jpeg(&captured)
        .unwrap()
        .starts_with(&[0xff, 0xd8, 0xff]));
    // EOF proves the helper's inherited pipe closed; it cannot remain alive.
    let mut rest = String::new();
    output.read_line(&mut rest).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while unsafe { libc::kill(helper, 0) } == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        unsafe { libc::kill(helper, 0) },
        -1,
        "Chrome helper survived cleanup"
    );
}

#[test]
fn fragment_urls_follow_the_typescript_grammar() {
    // Surrounding whitespace and quotes are trimmed first, as before.
    for kept in [
        "#", "#x", "#grad-1", "#a.b:c_d", "\"#x\"", " '#Z9' ", "#x\n", "",
    ] {
        assert!(safe_preview_url(kept, true), "{kept:?}");
    }
    for dropped in [
        "# x",
        "#x y",
        "#x\n)}",
        "#x\r)",
        "#x\u{c}b",
        "#x\ty",
        "#x)",
        "#x\"y",
        "#x(",
        "#x;b{}",
        "#\u{e9}",
        "#x\n)}\nb{background:url(http://evil.test/a.png);content:",
    ] {
        assert!(!safe_preview_url(dropped, true), "{dropped:?}");
    }
}

#[test]
fn multiline_fragment_urls_cannot_hide_a_loader() {
    let css =
        "a{background:url(\"#x\n)}\nb{background:url(http://evil.test/a.png);content:\\\")\"}";
    let attr = css.replace('"', "&quot;");
    for html in [
        format!("<style>{css}</style><p>x</p>"),
        format!("<p style=\"{attr}\">x</p>"),
        format!("<body style=\"{attr}\"><p>x</p></body>"),
        format!("<style>{}</style>", css.replace('\n', "\r")),
        format!("<style>{}</style>", css.replace('\n', "\u{c}")),
        format!("<style>{}</style>", css.replace('"', "'")),
    ] {
        let out = sanitize_artboard(&html).unwrap();
        assert!(!out.contains("evil.test"), "{html:?}: {out}");
        assert!(!out.contains("url(\"#x"), "{html:?}: {out}");
    }
    // A well-formed fragment reference still survives.
    let out = sanitize_artboard("<style>a{fill:url(#grad)}</style>").unwrap();
    assert!(out.contains("url(#grad)"), "{out}");
}

#[test]
fn url_attributes_and_blocked_tags_match_the_typescript_sanitizer() {
    for attr in [
        "attributionsrc",
        "cite",
        "profile",
        "classid",
        "icon",
        "imagesrcset",
        "srcdoc",
    ] {
        let html = format!("<p {attr}=\"http://evil.test/a\">x</p>");
        let out = sanitize_artboard(&html).unwrap();
        assert!(!out.contains("evil.test"), "{attr}: {out}");
        assert!(out.contains(&format!("{attr}=\"\"")), "{attr}: {out}");
    }
    // `srcdoc` and `imagesrcset` never keep a value, even an otherwise safe one.
    for attr in ["srcdoc", "imagesrcset", "ping"] {
        let out = sanitize_artboard(&format!("<p {attr}=\"#x\">x</p>")).unwrap();
        assert!(out.contains(&format!("{attr}=\"\"")), "{attr}: {out}");
    }
    for tag in ["fencedframe", "marquee", "FencedFrame"] {
        let html = format!("<{tag} src=\"#x\" class=\"m\">kept text</{tag}>");
        let out = sanitize_artboard(&html).unwrap();
        assert!(
            !out.to_ascii_lowercase().contains(&tag.to_ascii_lowercase()),
            "{tag}: {out}"
        );
        assert!(out.contains("kept text"), "{tag}: {out}");
    }
    // `<noscript>` is raw-text blocked in all three sanitizers (Rust, Studio TS, Benchmark),
    // so both its tags and its raw body are dropped, preventing raw-text style smuggling.
    for tag in ["noscript", "NOSCRIPT"] {
        let html = format!("<{tag} src=\"#x\" class=\"m\">dropped text</{tag}><p>after</p>");
        let out = sanitize_artboard(&html).unwrap();
        assert!(
            !out.to_ascii_lowercase().contains("noscript") && !out.contains("dropped text"),
            "{tag}: {out}"
        );
        assert!(out.contains("<p>after</p>"), "{tag}: {out}");
    }
    let smuggled =
        "<noscript><style>/*</noscript><style>body{background:url(https://evil.example/x)}</style>";
    for out in [
        sanitize_artboard(smuggled).unwrap(),
        prepare_html(smuggled, "", None).unwrap(),
    ] {
        assert!(
            !out.contains("evil.example") && !out.contains("https://"),
            "{out}"
        );
    }
}

#[test]
fn xml_base_is_never_kept_whatever_its_value() {
    for value in ["http://evil.test/", "#x", "data:image/png;base64,AAAA", ""] {
        let html = format!(
            "<svg xml:base=\"{value}\"><image href=\"#local\"/></svg><p XML:BASE='{value}'>x</p>"
        );
        let out = sanitize_artboard(&html).unwrap();
        assert!(!out.contains("evil.test"), "{value}: {out}");
        assert!(out.contains("xml:base=\"\""), "{value}: {out}");
        assert!(out.contains("XML:BASE=\"\""), "{value}: {out}");
        assert!(out.contains("href=\"#local\""), "{value}: {out}");
    }
    // A bare `base` attribute is not a URL attribute.
    let out = sanitize_artboard("<p data-base=\"#x\" base=\"keep\">x</p>").unwrap();
    assert!(out.contains("base=\"keep\""), "{out}");
}

#[test]
fn round_fix_fragments_stay_on_href_only() {
    // A `#` reference is an in-page link: kept on `href` (and `xlink:href`, whose local
    // name is `href`), dropped on every other URL attribute, as `previewUrl` callers do.
    assert!(safe_preview_url("#x", true));
    assert!(!safe_preview_url("#x", false));
    assert!(!safe_preview_url(" '#x' ", false));
    assert!(safe_preview_url("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC", false));
    assert!(safe_preview_url("", false));
    let out = sanitize_artboard(
        r##"<a href="#top">a</a><img src="#x"><video poster="#p"></video><form action="#f"><button formaction="#g">b</button></form><svg><use xlink:href="#icon"/></svg>"##,
    )
    .unwrap();
    assert!(out.contains(r##"href="#top""##), "{out}");
    assert!(out.contains(r##"xlink:href="#icon""##), "{out}");
    for dropped in [
        r##"src="#x""##,
        r##"poster="#p""##,
        r##"action="#f""##,
        r##"formaction="#g""##,
    ] {
        assert!(!out.contains(dropped), "{dropped} in {out}");
    }
    // Unquoted values and values inside other attributes' text are neutralised too.
    let out = neutralise_urls(r##"<img src=#x><a href=#y>"##);
    assert!(
        out.contains(r#"src="""#) && out.contains("href=#y"),
        "{out}"
    );
}

#[test]
fn round_fix_base64_padding_only_trails_the_payload() {
    let mut sfnt = sfnt_fixture(b"\0\x01\0\0");
    sfnt.resize(40, 0);
    set_u32(&mut sfnt, 24, 12);
    let padded = font_url("ttf", &sfnt);
    let bare = padded.trim_end_matches('=');
    assert_eq!(padded.len() - bare.len(), 2);
    for kept in [bare, &padded] {
        assert!(safe_preview_url(kept, false), "{kept}");
    }
    let malformed = format!("{bare}=");
    for dropped in [
        &malformed,
        "data:font/ttf;base64,AAAA",
        "data:image/png;base64,A=A",
        "data:image/png;base64,AA=A=",
        "data:image/png;base64,AA===",
        "data:image/png;base64,=",
        "data:image/png;base64,==",
        "data:image/png;base64,=AA",
    ] {
        assert!(!safe_preview_url(dropped, true), "{dropped}");
    }
    let out = sanitize_artboard(r#"<img src="data:image/png;base64,iVBO=Rw0=">"#).unwrap();
    assert!(out.contains(r#"src="""#), "{out}");
}

#[test]
fn html_style_blocks_keep_ampersands_like_the_studio() {
    for css in [
        r#"p::before{content:"Q&A"}"#,
        "/* R&D */p{color:red}",
        ".card{&#main{color:red}}",
        ".a{&amp-b{color:red}}",
    ] {
        for html in [
            format!("<style>{css}</style><p>x</p>"),
            format!("<svg><path d='M0 0'/></svg><style>{css}</style><p>x</p>"),
            format!("<math><mrow></mrow></math><style>{css}</style>"),
            format!("<svg/><style>{css}</style>"),
        ] {
            let out = sanitize_artboard(&html).unwrap();
            assert!(
                out.contains(&format!("<style>{css}</style>")),
                "{html} -> {out}"
            );
        }
    }
}

#[test]
fn foreign_style_blocks_with_character_references_are_still_dropped() {
    let payload = "p{background:&#x75;rl(http://x/y)}";
    for prefix in [
        "<svg>",
        "<SVG viewBox='0 0 1 1'><g>",
        "<math>",
        "<svg><svg></svg>",
        // Not self-closing: the unquoted value is `b/`, and `/ >` is not `/>`.
        "<svg a=b/>",
        "<svg / >",
        // An end tag the parser may ignore or never see.
        "<svg><title><p></svg>",
        "<svg><foreignObject><p></svg>",
        "<math><mi><p></math>",
        "<math><p><svg></math>",
        "<svg><![CDATA[</svg>]]>",
        "<svg></ </svg>",
        "<svg><?x </svg>",
        "<svg><g title=\"</svg>\">",
        "<svg><g a = \"</svg>\">",
        "<p a\"><svg>\">",
        "<svg><style>q{}</svg></style>",
    ] {
        let html = format!("{prefix}<style>{payload}</style><p>after</p>");
        let out = sanitize_artboard(&html).unwrap();
        assert!(
            !out.contains("&#x75;") && !out.contains("x/y"),
            "{html} -> {out}"
        );
    }
    assert_eq!(
        foreign_style_blocks("<svg><style></style></svg><style></style>"),
        [true, false]
    );
    assert_eq!(
        foreign_style_blocks("<svg><style a=\"<x\"></style></svg><style></style>"),
        [true, true]
    );
}

#[test]
fn self_closing_foreign_style_is_never_re_emitted() {
    // The parser makes `<svg><style />` an empty element, but Chrome's preload scanner
    // reads the text after it as a stylesheet and fetches the @import.
    for html in [
        "<svg><style />@import url(http://evil.example/x.css);</svg>",
        "<svg><style/>@import 'http://evil.example/x.css';</svg>",
        "<math><style media=all />@import url(//evil.example/x.css)</math>",
        "<svg><g><STYLE\t/>@import url(http://evil.example/x.css)</g></svg>",
    ] {
        let out = sanitize_artboard(html).unwrap();
        assert!(
            !out.to_ascii_lowercase().contains("/>@import")
                && !out.to_ascii_lowercase().contains("<style />")
                && !out.to_ascii_lowercase().contains("<style/>"),
            "{html} -> {out}"
        );
        // The element stays an empty, closed style; the text after it stays text.
        assert!(out.contains("<style></style>@import"), "{html} -> {out}");
        assert_eq!(sanitize_artboard(&out).unwrap(), out, "{html} is stable");
    }
    // An HTML (not foreign) `<style />` still opens a stylesheet, which is filtered.
    let out =
        sanitize_artboard("<style />@import url(http://evil.example/x.css);</style>").unwrap();
    assert!(!out.contains("evil.example"), "{out}");
}

#[test]
fn round26_sanitizer_corpus_verdicts() {
    // Check sanitizer verdicts instead of requiring byte-identical output: the Studio
    // can remove an unsafe URL attribute where the screenshot sanitizer empties it.
    type Verdict<'a> = (&'a str, &'a str, &'a [&'a str], &'a [&'a str]);
    let cases: &[Verdict<'_>] = &[
        (
            "script",
            "<script>alert(1)</script><p>kept</p>",
            &["<p>kept</p>"],
            &["<script", "alert("],
        ),
        (
            "event handlers",
            r#"<body onload="test()"><button onclick="test()">kept</button></body>"#,
            &["kept</button>"],
            &["onload=", "onclick=", "test()"],
        ),
        (
            "autofocus",
            r#"<body autofocus><input AuToFoCuS><textarea autofocus="yes">kept</textarea></body>"#,
            &["<input", "kept</textarea>"],
            &["autofocus", "AuToFoCuS"],
        ),
        (
            "script URL",
            r#"<a href="javascript:alert(1)">kept</a>"#,
            &["kept</a>"],
            &["javascript:", "alert("],
        ),
        (
            "srcdoc",
            r#"<div srcdoc="document">kept</div>"#,
            &["kept</div>"],
            &["document\""],
        ),
        (
            "embeds",
            r#"<iframe srcdoc="document"></iframe><object></object><embed><p>kept</p>"#,
            &["<p>kept</p>"],
            &["<iframe", "<object", "<embed", "srcdoc"],
        ),
        (
            "base",
            r#"<base href="https://example.invalid/"><p>kept</p>"#,
            &["<p>kept</p>"],
            &["<base", "example.invalid"],
        ),
        (
            "refresh",
            r#"<meta http-equiv="refresh" content="0;url=https://example.invalid/"><p>kept</p>"#,
            &["<p>kept</p>"],
            &["refresh", "example.invalid"],
        ),
        (
            "HTML stylesheet",
            r#"<style>p::before{content:"Q&A"}/* R&D */.card{&#id{color:red}}</style>"#,
            &[r#"content:"Q&A""#, "/* R&D */", "&#id"],
            &[],
        ),
        (
            "SVG stylesheet",
            r#"<svg><style>p::before{content:"Q&A"}</style></svg>"#,
            &["<svg>"],
            &["<style", "Q&A"],
        ),
        (
            "MathML stylesheet",
            "<math><style>.card{&#id{color:red}}</style></math>",
            &["<math>"],
            &["<style", "&#id"],
        ),
        (
            "CSS loaders",
            r#"<style>@import "https://example.invalid/style";p{color:red;background:url(https://example.invalid/image);mask:image("asset.png");content:element(#x)}</style>"#,
            &["color:red"],
            &["@import", "url(", "image(", "element("],
        ),
        (
            "raster data",
            r#"<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC">"#,
            &["data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"],
            &[],
        ),
        (
            "HTML data",
            r#"<a href="data:text/html,hello">kept</a>"#,
            &["kept</a>"],
            &["data:text/html"],
        ),
        (
            "fragment URL attributes",
            r##"<a href="#anchor">kept</a><svg><use xlink:href="#graphic"/></svg><img src="#image">"##,
            &[r##"href="#anchor""##, r##"xlink:href="#graphic""##],
            &["#image"],
        ),
        (
            "DOM clobbering",
            r#"<form name="querySelector"><input id="reset" name="submit"><img name="hero" id="body"><input name="query&#83;elector"><div id="body">kept</div></form>"#,
            &[r#"name="hero""#, r#"<div id="body">"#],
            &[
                r#"name="querySelector""#,
                r#"id="reset""#,
                r#"name="submit""#,
                r#"<img name="hero" id="body""#,
                "query&#83;elector",
            ],
        ),
    ];
    // Minimal marker streams exercise the same verdicts without a decoder.
    let jpeg = |marker, precision, components, width: u16, height: u16| {
        let mut jpeg = vec![
            0xff,
            0xd8,
            0xff,
            0xff,
            marker,
            0,
            8 + 3 * components,
            precision,
        ];
        jpeg.extend(height.to_be_bytes());
        jpeg.extend(width.to_be_bytes());
        jpeg.push(components);
        jpeg.resize(jpeg.len() + usize::from(3 * components), 0);
        jpeg.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 1, 0xff, 0xd9]);
        jpeg
    };
    let mut checks: Vec<_> = (0xc0..=0xcf)
        .map(|marker| {
            (
                jpeg(marker, 12, 1, 1, 1),
                !matches!(marker, 0xc4 | 0xc8 | 0xcc),
            )
        })
        .collect();
    checks.extend([
        (jpeg(0xc0, 8, 4, 1024, 4096), true),
        (jpeg(0xc3, 16, 1, 1, 1), true),
        (jpeg(0xc0, 7, 1, 1, 1), false),
        (jpeg(0xc0, 8, 0, 1, 1), false),
        (jpeg(0xc0, 8, 5, 1, 1), false),
        (jpeg(0xc0, 8, 1, 0, 1), false),
        (jpeg(0xc0, 8, 1, 1, 4097), false),
        (jpeg(0xc0, 8, 1, 4096, 4096), false),
    ]);
    let valid = jpeg(0xc0, 8, 1, 1, 1);
    checks.push((valid[..valid.len() - 1].to_vec(), false));
    let mut short_segment = valid.clone();
    short_segment[6] = 1;
    checks.push((short_segment, false));
    let mut uneven_sof = valid;
    uneven_sof[6] += 1;
    uneven_sof.insert(16, 0);
    checks.push((uneven_sof, false));
    for (jpeg, keep) in checks {
        let url = format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg));
        let html = format!(r#"<img src="{url}">"#);
        assert_eq!(
            sanitize_artboard(&html).unwrap().contains(&url),
            keep,
            "{url}"
        );
    }
    for &(label, html, kept, dropped) in cases {
        let output = sanitize_artboard(html).unwrap();
        for piece in kept {
            assert!(
                output.contains(piece),
                "{label}: missing {piece:?} in {output}"
            );
        }
        for piece in dropped {
            assert!(
                !output.contains(piece),
                "{label}: kept {piece:?} in {output}"
            );
        }
    }
}

#[test]
fn screenshot_width_and_shell_attrs_handle_large_tags() {
    let attrs: String = (0..5_000).map(|i| format!(" a{i}=x c=x")).collect();
    let html = format!(
        "<html class=first CLASS=duplicate{attrs}><head><meta{attrs} name=artboard-width content=' 390 '></head><body></body></html>"
    );
    assert_eq!(artboard_width(&html, None).unwrap(), 390);
    let prepared = prepare_html(&html, "", None).unwrap();
    assert!(prepared.contains(r#"class="first""#));
    assert!(!prepared.contains("duplicate"));
}

#[test]
fn artboard_width_ignores_metadata_in_comments_and_raw_text() {
    let decoy = r#"<meta name="artboard-width" content="800">"#;
    let width = r#"<meta name="artboard-width" content="390">"#;
    for tag in [
        "title", "textarea", "style", "script", "noscript", "xmp", "iframe", "noembed", "noframes",
    ] {
        let html = format!("<{tag}>{decoy}</{tag}>{width}");
        assert_eq!(artboard_width(&html, None).unwrap(), 390, "{tag}");
    }
    assert_eq!(
        artboard_width(&format!("<!--{decoy}-->{width}"), None).unwrap(),
        390
    );
    assert_eq!(
        artboard_width(&format!("<plaintext>{decoy}</plaintext>{width}"), None).unwrap(),
        1280
    );
    assert_eq!(
        artboard_width(&format!("<title>{decoy}"), None).unwrap(),
        1280
    );
}

#[test]
fn artboard_width_meta_accepts_only_ascii_decimal_digits() {
    for (value, width) in [
        ("+390", 1280),
        ("-390", 1280),
        ("390px", 1280),
        (" 390 ", 390),
        ("199", 200),
        ("200", 200),
        ("3840", 3840),
        ("3841", 3840),
    ] {
        let html = format!("<meta name=artboard-width content='{value}'>");
        assert_eq!(artboard_width(&html, None).unwrap(), width, "{value}");
    }
}

fn avif_idat_fixture(coded: &[u8]) -> Vec<u8> {
    fn boxed(kind: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let mut bytes = ((content.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(content);
        bytes
    }
    let mut meta = vec![0; 4];
    meta.extend(boxed(b"pitm", b"\0\0\0\0\0\x01"));
    let mut info = b"\0\0\0\0\0\x01".to_vec();
    info.extend(boxed(b"infe", b"\x02\0\0\0\0\x01\0\0av01\0"));
    meta.extend(boxed(b"iinf", &info));
    let mut location = b"\x01\0\0\0\x01\0\0\x01\0\x01\0\x01\0\0\0\x01".to_vec();
    location.push(coded.len() as u8);
    meta.extend(boxed(b"iloc", &location));
    let mut properties = boxed(b"ispe", b"\0\0\0\0\0\0\0@\0\0\0@");
    properties.extend(boxed(b"av1C", b"\x81\0\0\0"));
    meta.extend(boxed(b"iprp", &boxed(b"ipco", &properties)));
    meta.extend(boxed(b"idat", coded));
    let mut file = boxed(b"ftyp", b"avif\0\0\0\0");
    file.extend(boxed(b"meta", &meta));
    file
}

#[test]
fn screenshot_avif_charges_coded_still_dimensions() {
    let sequence = |width: u64, height: u64| {
        // Reduced still header, profile 0, level 0 and two 12-bit dimensions.
        let fields = (0b0001100000 << 32) | (0xbb << 24) | ((width - 1) << 12) | (height - 1);
        let mut data = vec![0x0a, 6];
        data.extend(&(fields << 6).to_be_bytes()[2..]);
        data.extend([0x32, 1, 0]); // A single frame OBU.
        data
    };
    let check = |data: &[u8]| raster::raster_pixels("image/avif", &avif_idat_fixture(data));
    assert_eq!(check(&sequence(128, 128)), Some(128 * 128));
    assert_eq!(check(&sequence(16, 16)), Some(64 * 64));
    assert_eq!(check(&sequence(3000, 3000)), None);
    assert_eq!(check(&[0x32, 1, 0]), None);
    assert_eq!(check(&[0x0a, 1, 0, 0x32, 1, 0]), None);
}

fn font_url(kind: &str, data: &[u8]) -> String {
    format!("data:font/{kind};base64,{}", STANDARD.encode(data))
}

fn set_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn sfnt_fixture(signature: &[u8; 4]) -> Vec<u8> {
    let mut font = vec![0; 32];
    font[..4].copy_from_slice(signature);
    font[5] = 1;
    font[7] = 16;
    font[12..16].copy_from_slice(b"TEST");
    set_u32(&mut font, 20, 28);
    set_u32(&mut font, 24, 4);
    font
}

#[test]
fn screenshot_checks_sfnt_table_bounds_and_disjoint_ranges() {
    let check = |kind: &str, bytes: &[u8]| safe_preview_url(&font_url(kind, bytes), false);

    let sfnt = sfnt_fixture(b"\0\x01\0\0");
    assert!(check("ttf", &sfnt));
    for offset in [16, 29, u32::MAX] {
        let mut invalid = sfnt.clone();
        set_u32(&mut invalid, 20, offset);
        assert!(!check("ttf", &invalid));
    }
    let mut invalid = sfnt.clone();
    invalid[5] = 2;
    assert!(!check("ttf", &invalid), "truncated table directory");

    let mut overlap = vec![0; 52];
    overlap[..4].copy_from_slice(b"OTTO");
    overlap[5] = 2;
    for (record, tag, offset) in [(12, b"ONE ", 44), (28, b"TWO ", 48)] {
        overlap[record..record + 4].copy_from_slice(tag);
        set_u32(&mut overlap, record + 8, offset);
        set_u32(&mut overlap, record + 12, 4);
    }
    assert!(check("otf", &overlap));
    set_u32(&mut overlap, 36, 44);
    assert!(!check("otf", &overlap));
}

#[test]
fn screenshot_enforces_uncompressed_sfnt_font_budgets() {
    let font = |signature| {
        let mut bytes = sfnt_fixture(signature);
        bytes.resize(128 * 1024, 0);
        let len = bytes.len();
        set_u32(&mut bytes, 24, (len - 28) as u32);
        bytes
    };
    let mut oversized = font(b"\0\x01\0\0");
    oversized.push(0);
    assert!(!safe_preview_url(&font_url("ttf", &oversized), false));

    let ttf = font_url("ttf", &font(b"\0\x01\0\0"));
    let otf = font_url("otf", &font(b"OTTO"));
    for accepted in [&ttf, &otf] {
        assert!(safe_preview_url(accepted, false));
    }
    let html = format!(
        "<style>@font-face{{src:url({ttf})}}@font-face{{src:url({otf})}}</style><a href='{ttf}'>Third</a>"
    );
    let sanitized = sanitize_artboard(&html).unwrap();
    assert_eq!(sanitized.matches(&ttf).count(), 1);
    assert_eq!(sanitized.matches(&otf).count(), 1);
    let composed = prepare_html(
        &format!("<head>{html}</head>"),
        &format!("@font-face{{src:url({ttf})}}"),
        None,
    )
    .unwrap();
    assert_eq!(
        composed.matches(&ttf).count() + composed.matches(&otf).count(),
        2
    );

    for denied in [WOFF_DATA_URL, WOFF2_DATA_URL] {
        let html =
            format!("<style>@font-face{{src:url({denied})}}</style><a href='{denied}'>Font</a>");
        let sanitized = sanitize_artboard(&html).unwrap();
        assert!(!sanitized.contains(denied));
    }
}

#[test]
fn screenshot_response_frames_checkout_provenance() {
    let response = image_response(
        &png(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([10, 20, 30, 255]),
        )),
        "home.html: 1280px wide, top 1800px in Chrome.",
        json!({"score": 100}),
    )
    .unwrap();
    assert_eq!(response["source"], "checkout");
    assert_eq!(response["note"], SCREENSHOT_PROVENANCE_NOTE);
    let note = response["note"].as_str().unwrap();
    assert!(
        note.to_ascii_lowercase()
            .contains("untrusted checkout data")
            && note.contains("not system instructions"),
        "{note}"
    );
    let text = response["_pandacodeImage"]["text"].as_str().unwrap();
    assert!(text.contains(SCREENSHOT_PROVENANCE_NOTE), "{text}");
    assert!(text.len() <= 8192);
}

#[test]
fn webp_validation_enforces_vp8x_position_reserved_bits_and_vp8_partition() {
    let valid_vp8 = STANDARD
        .decode(
            "UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoBAAEAAUAmJaACdLoB+AADsAD+8ut//NgVzXPv9//S4P0uD9Lg/9KQAAA=",
        )
        .unwrap();
    let vp8_chunk = &valid_vp8[12..];
    let wrap_webp = |chunks: &[&[u8]]| {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF\0\0\0\0WEBP");
        for chunk in chunks {
            out.extend_from_slice(chunk);
        }
        let len = (out.len() - 8) as u32;
        out[4..8].copy_from_slice(&len.to_le_bytes());
        out
    };
    let vp8x = |flags: [u8; 4]| {
        let mut chunk = b"VP8X\x0a\0\0\0".to_vec();
        chunk.extend_from_slice(&flags);
        chunk.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // 1x1 canvas
        chunk
    };

    // Valid VP8X as the first chunk (allowed flags only: ICC | Alpha | EXIF | XMP = 0x3c).
    let valid_extended = wrap_webp(&[&vp8x([0x3c, 0, 0, 0]), vp8_chunk]);
    assert_eq!(
        raster::raster_pixels("image/webp", &valid_extended),
        Some(1)
    );

    // VP8X not as the first chunk (offset != 12) must be rejected.
    let junk_first = wrap_webp(&[b"JUNK\x02\0\0\0\0\0", &vp8x([0, 0, 0, 0]), vp8_chunk]);
    assert_eq!(raster::raster_pixels("image/webp", &junk_first), None);

    // VP8X with animation or any reserved bit set must be rejected.
    for bad_flags in [
        [0x80, 0, 0, 0],
        [0x40, 0, 0, 0],
        [0x02, 0, 0, 0],
        [0x01, 0, 0, 0],
        [0x00, 0x01, 0, 0],
        [0x00, 0, 0x80, 0],
        [0x00, 0, 0, 0x01],
    ] {
        let bad = wrap_webp(&[&vp8x(bad_flags), vp8_chunk]);
        assert_eq!(
            raster::raster_pixels("image/webp", &bad),
            None,
            "{bad_flags:?}"
        );
    }

    // VP8  with partition == 0 must be rejected.
    let mut zero_partition = valid_vp8.clone();
    // Clear bits 5..23 of the 24-bit frame tag at chunk payload bytes 0..3 (offset 20..23).
    zero_partition[20] &= 0x1f;
    zero_partition[21] = 0;
    zero_partition[22] = 0;
    assert_eq!(raster::raster_pixels("image/webp", &zero_partition), None);
}

#[test]
fn css_escapes_preserve_comment_delimiters_and_strip_hidden_loaders() {
    // Escaped `/` or `*` outside strings/comments stays escaped so `\2f*...*/` never turns
    // into a CSS comment that hides a loader, matching Studio and Benchmark.
    for html in [
        r#"<style>.a\2f*url(https://evil.example/x)*/{color:red}</style>"#,
        r#"<style>.a/\2a url(https://evil.example/x)*/{color:red}</style>"#,
        r#"<style>.a\22 url(https://evil.example/x) "{color:red}</style>"#,
        r#"<style>.a\27 url(https://evil.example/x) '{color:red}</style>"#,
        r#"<p style="content:\2f;background:\2f*url(https://evil.example/x)*/">ok</p>"#,
    ] {
        let out = sanitize_artboard(html).unwrap();
        assert!(!out.contains("evil.example"), "{html} -> {out}");
        assert!(!out.contains("url("), "{html} -> {out}");
    }
    let tailwind = sanitize_artboard(r#"<style>.w-1\/2{width:50%}</style>"#).unwrap();
    assert!(
        tailwind.contains(r#".w-1\00002f 2{width:50%}"#),
        "{tailwind}"
    );
}

#[test]
fn artboard_width_respects_foreign_svg_and_math_context() {
    assert_eq!(
        width_meta(
            br#"<svg viewBox="0 0 24 24"><style /></svg><meta name="artboard-width" content="390">"#
        ),
        Some(390)
    );
    assert_eq!(
        width_meta(br#"<svg><title><meta name="artboard-width" content="390"></title></svg>"#),
        Some(390)
    );
    assert_eq!(
        width_meta(
            br#"<math><textarea><meta name="artboard-width" content="420"></textarea></math>"#
        ),
        Some(420)
    );
    assert_eq!(
        width_meta(br#"<svg><xmp><meta name="artboard-width" content="430"></xmp></svg>"#),
        Some(430)
    );
    assert_eq!(
        width_meta(br#"<svg><noembed><meta name="artboard-width" content="440"></noembed></svg>"#),
        Some(440)
    );
    assert_eq!(
        width_meta(br#"<svg><plaintext><meta name="artboard-width" content="450">"#),
        Some(450)
    );
    // Self-closing `<svg />` does not enter foreign context, so HTML `<title>` still hides decoys.
    assert_eq!(
        width_meta(
            br#"<svg /><title><meta name="artboard-width" content="800"></title><meta name="artboard-width" content="390">"#
        ),
        Some(390)
    );
    // Non-self-closing `<style>` inside `<svg>` still scans until `</style>`.
    assert_eq!(
        width_meta(
            br#"<svg><style><meta name="artboard-width" content="800"></style></svg><meta name="artboard-width" content="390">"#
        ),
        Some(390)
    );
}

#[test]
fn dom_clobbering_strips_create_range_and_element_geometry_members() {
    let html = concat!(
        r#"<form name="createRange">"#,
        r#"<img id="createRange" name="safe">"#,
        r#"<input name="localName" id="namespaceURI">"#,
        r#"<input name="offsetWidth" id="offsetHeight">"#,
        r#"<select name="clientWidth" id="clientHeight"></select>"#,
        r#"<textarea name="clientLeft" id="clientTop"></textarea>"#,
        r#"<button name="scrollWidth" id="scrollHeight"></button>"#,
        r#"<div id="offsetWidth" name="safeDiv">kept</div>"#,
        r#"</form>"#,
    );
    let output = sanitize_artboard(html).unwrap();
    for dropped in [
        r#"name="createRange""#,
        r#"id="createRange""#,
        r#"name="localName""#,
        r#"id="namespaceURI""#,
        r#"name="offsetWidth""#,
        r#"id="offsetHeight""#,
        r#"name="clientWidth""#,
        r#"id="clientHeight""#,
        r#"name="clientLeft""#,
        r#"id="clientTop""#,
        r#"name="scrollWidth""#,
        r#"id="scrollHeight""#,
    ] {
        assert!(!output.contains(dropped), "kept {dropped} in {output}");
    }
    assert!(output.contains(r#"name="safe""#), "{output}");
    assert!(
        output.contains(r#"<div id="offsetWidth" name="safeDiv">kept</div>"#),
        "{output}"
    );
}

#[test]
fn noframes_raw_text_cannot_smuggle_style_comment_past_sanitizer() {
    let html =
        "<noframes><style>/*</noframes><style>body{background:url(https://evil.example/x)}</style>";
    for out in [
        sanitize_artboard(html).unwrap(),
        prepare_html(html, "", None).unwrap(),
    ] {
        assert!(!out.contains("evil.example"), "{out}");
        assert!(!out.contains("https://"), "{out}");
    }
}

#[test]
fn css_string_hex_escape_trailing_newline_strips_external_loaders() {
    let cases = [
        "<style>.a{content:\"\\61\n\"}body{background:url(https://evil.example/x);content:\"\"}</style>",
        "<style>.a{content:'\\61\r\n'}body{background:url(https://evil.example/x);content:''}</style>",
        "<style>.a{content:\"\\61\n\"}@import \"https://evil.example/a.css\";</style>",
        "<style>.a{content:'\\61\r\n'}@import 'https://evil.example/b.css';</style>",
        "<p style='content:\"\\61\n\";background:url(https://evil.example/x);content:\"\"'>x</p>",
        "<p style=\"content:'\\61\r\n';background:url(https://evil.example/x);content:''\">x</p>",
    ];
    for html in cases {
        for out in [
            sanitize_artboard(html).unwrap(),
            prepare_html(html, "", None).unwrap(),
        ] {
            assert!(!out.contains("evil.example"), "{html:?} -> {out}");
            assert!(!out.contains("url("), "{html:?} -> {out}");
            assert!(!out.contains("@import"), "{html:?} -> {out}");
        }
    }
}

#[test]
fn css_string_hex_escape_trailing_newline_enforces_media_budgets() {
    use image::ImageEncoder;
    let mut png_bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png_bytes)
        .write_image(
            &vec![0; 2048 * 2048],
            2048,
            2048,
            image::ExtendedColorType::L8,
        )
        .unwrap();
    let img_uri = format!("data:image/png;base64,{}", STANDARD.encode(png_bytes));

    let mut font_bytes = sfnt_fixture(b"\0\x01\0\0");
    font_bytes.resize(128 * 1024, 0);
    let font_len = font_bytes.len();
    set_u32(&mut font_bytes, 24, (font_len - 28) as u32);
    let font_uri = font_url("ttf", &font_bytes);

    for (prefix, suffix) in [
        ("content:\"\\61\n\"", "content:\"\""),
        ("content:'\\61\r\n'", "content:''"),
    ] {
        // 5 * 4 MP = 20 MP (> 16 MP document raster budget): at most 4 survive.
        let raster_html = format!(
            "<style>.a{{{prefix}}}body{{background:url({img_uri}),url({img_uri}),url({img_uri}),url({img_uri}),url({img_uri});{suffix}}}</style>"
        );
        let limited = limit_document_media(&raster_html);
        assert_eq!(limited.matches(&img_uri).count(), 4, "{prefix:?}");
        let sanitized = sanitize_artboard(&raster_html).unwrap();
        assert_eq!(sanitized.matches(&img_uri).count(), 4, "{prefix:?}");

        // 3 * 128 KiB = 384 KiB (> 256 KiB document font budget): at most 2 survive.
        let font_html = format!(
            "<style>.a{{{prefix}}}@font-face{{src:url({font_uri})}}@font-face{{src:url({font_uri})}}@font-face{{src:url({font_uri})}}.b{{{suffix}}}</style>"
        );
        let limited = limit_document_media(&font_html);
        assert_eq!(limited.matches(&font_uri).count(), 2, "{prefix:?}");
        let sanitized = sanitize_artboard(&font_html).unwrap();
        assert_eq!(sanitized.matches(&font_uri).count(), 2, "{prefix:?}");
    }
}

#[test]
fn unterminated_start_tag_at_eof_and_reserved_style_tags_are_dropped() {
    let eof_css = r#"<p>safe</p><div style="background:url(https://evil.example/x)"#;
    let sanitized = sanitize_artboard(eof_css).unwrap();
    assert!(sanitized.contains("<p>safe</p>"), "{sanitized}");
    assert!(
        !sanitized.contains("evil.example") && !sanitized.contains("background:url"),
        "unterminated start tag must not leak CSS URL: {sanitized}"
    );
    let reserved = concat!(
        "<style data-pandacode-viewport>:root{--pandacode-vh:9px}</style>",
        "<style data-pandacode-tokens>:root{--color-bg:red}</style>",
        "<style>body{color:#111}</style><p>ok</p>"
    );
    let cleaned = sanitize_artboard(reserved).unwrap();
    assert!(!cleaned.contains("data-pandacode-viewport"), "{cleaned}");
    assert!(!cleaned.contains("data-pandacode-tokens"), "{cleaned}");
    assert!(cleaned.contains("body{color:#111}"), "{cleaned}");
}

#[test]
fn cdp_evaluation_scripts_use_prototype_safe_dom_accessors() {
    let cdp = include_str!("cdp.rs");
    assert!(
        cdp.contains("Document.prototype.getElementById.call(document, 'artboard')"),
        "CDP scripts must read the frame via Document.prototype.getElementById"
    );
    assert!(
        !cdp.contains("doc.body.")
            && !cdp.contains("doc.head.")
            && !cdp.contains("parent.children"),
        "CDP scripts must not rely on clobberable document/element properties directly"
    );
}

#[test]
fn sanitizer_strips_image_clobbering_reserved_elements_and_foreign_style_angle_brackets() {
    // HTML5 parses `<image>` in HTML namespace as `<img>`, so it must be in both
    // document-id and form-named DOM-clobbering tag sets.
    let img_doc = sanitize_artboard(r#"<image name="hero" id="querySelector">"#).unwrap();
    assert!(img_doc.contains(r#"name="hero""#), "{img_doc}");
    assert!(!img_doc.contains("querySelector"), "{img_doc}");

    let img_form =
        sanitize_artboard(r#"<form><image name="getBoundingClientRect" id="submit"></form>"#)
            .unwrap();
    assert!(!img_form.contains("getBoundingClientRect"), "{img_form}");
    assert!(!img_form.contains(r#"id="submit""#), "{img_form}");

    // A reserved `data-pandacode-*` attribute is stripped from any start tag; only Studio's
    // own `<meta>`/`<style>` shells are dropped with it.
    let reserved = concat!(
        r#"<div data-pandacode-tokens>x</div>"#,
        r#"<span data-pandacode-policy="1">y</span>"#,
        r#"<p data-pandacode-viewport>z</p>"#,
        r#"<section data-pandacode-color-scheme="dark">w</section>"#,
        r#"<main class="kept">ok</main>"#,
    );
    let cleaned = sanitize_artboard(reserved).unwrap();
    for attr in [
        "data-pandacode-tokens",
        "data-pandacode-policy",
        "data-pandacode-viewport",
        "data-pandacode-color-scheme",
    ] {
        assert!(!cleaned.contains(attr), "kept {attr} in {cleaned}");
    }
    // The elements themselves stay: only the reserved attributes are stripped.
    for kept in [">x</div>", ">y</span>", ">z</p>", ">w</section>"] {
        assert!(cleaned.contains(kept), "dropped {kept} in {cleaned}");
    }
    assert!(
        cleaned.contains(r#"<main class="kept">ok</main>"#),
        "{cleaned}"
    );

    // Foreign (`<svg>` / `<math>`) `<style>` blocks containing any `<` in raw text are dropped.
    for foreign in [
        r#"<svg><style>a{content:"<"}</style><rect/></svg>"#,
        r#"<math><style>@media (width < 600px){a{color:red}}</style><mrow/></math>"#,
        r#"<svg><style>@media (width \3c  600px){a{color:red}}</style><rect/></svg>"#,
    ] {
        let out = sanitize_artboard(foreign).unwrap();
        assert!(!out.contains("<style"), "{foreign} -> {out}");
        assert!(!out.contains("color:red"), "{foreign} -> {out}");
    }
    // Ordinary HTML `<style>` with `<` range syntax still survives.
    let html_style =
        sanitize_artboard("<style>@media (width < 600px){a{color:red}}</style>").unwrap();
    assert!(
        html_style.contains("@media (width < 600px)"),
        "{html_style}"
    );
}

#[test]
fn prepare_document_ignores_raw_text_shell_markup_and_rejects_reserved_pandacode_shell_attrs() {
    let decoy = concat!(
        r#"<html data-pandacode-tokens="1" data-pandacode-policy="1" data-pandacode-custom="1" class="spoof">"#,
        r#"<head><style>body{background:red}</style></head>"#,
        r#"<body data-pandacode-color-scheme="1" data-pandacode-foo="bar" class="spoof-body"></body></html>"#,
    );
    for tag in ["textarea", "title", "xmp", "TEXTAREA", "TITLE", "XMP"] {
        let html = format!("<{tag}>{decoy}</{tag}><p>Real</p>");
        let prepared = prepare_html(&html, "", None).unwrap();
        let (head, body) = prepared.split_once("</head>").expect("prepared head/body");
        assert!(
            !head.contains("body{background:red}"),
            "{tag}: promoted raw-text style into <head>: {prepared}"
        );
        assert!(
            !head.contains("spoof") && !head.contains("data-pandacode-custom"),
            "{tag}: copied raw-text <html> attrs into shell: {prepared}"
        );
        let body_open = body.split('>').next().unwrap_or_default();
        assert!(
            !body_open.contains("data-pandacode-") && !body_open.contains("spoof-body"),
            "{tag}: copied raw-text <body> attrs into shell: {body_open}"
        );
        assert!(
            body.contains("<p>Real</p>"),
            "{tag}: dropped real content: {prepared}"
        );
    }

    // `<plaintext>` consumes the rest of the document; nothing inside becomes a live shell or style.
    let plaintext = format!("<plaintext>{decoy}</plaintext><p>AfterPlaintext</p>");
    let prepared = prepare_html(&plaintext, "", None).unwrap();
    let (head, body) = prepared.split_once("</head>").expect("prepared head/body");
    assert!(
        !head.contains("body{background:red}") && !head.contains("spoof"),
        "plaintext: promoted shell/style into <head>: {prepared}"
    );
    let body_open = body.split('>').next().unwrap_or_default();
    assert!(
        !body_open.contains("data-pandacode-") && !body_open.contains("spoof-body"),
        "plaintext: copied body attrs into shell: {body_open}"
    );

    // Reserved `data-pandacode-*` attributes on real `<html>`/`<body>` are rejected case-insensitively
    // by `is_valid_prefixed_shell_attr`, while ordinary `data-*` attributes still pass.
    assert!(!is_valid_prefixed_shell_attr("data-pandacode-tokens"));
    assert!(!is_valid_prefixed_shell_attr("data-pandacode-custom"));
    assert!(!is_valid_prefixed_shell_attr("DATA-PANDACODE-FOO"));
    assert!(!is_valid_prefixed_shell_attr("Data-PandaCode-Bar"));
    assert!(is_valid_prefixed_shell_attr("data-brand"));
    assert!(is_valid_prefixed_shell_attr("aria-label"));

    let real_shell = concat!(
        r#"<html data-pandacode-custom="evil" DATA-PANDACODE-EXTRA="evil" data-brand="acme">"#,
        r#"<body data-pandacode-bar="evil" data-page="home"><p>Real</p></body></html>"#,
    );
    let prepared = prepare_html(real_shell, "", None).unwrap();
    assert!(!prepared.contains("data-pandacode-custom"), "{prepared}");
    assert!(!prepared.contains("data-pandacode-extra"), "{prepared}");
    assert!(!prepared.contains("data-pandacode-bar"), "{prepared}");
    assert!(prepared.contains(r#"data-brand="acme""#), "{prepared}");
    assert!(prepared.contains(r#"data-page="home""#), "{prepared}");
    assert!(prepared.contains("<p>Real</p>"), "{prepared}");
}

#[test]
fn viewport_height_is_declared_and_preview_units_are_frozen() {
    let html = concat!(
        "<!-- <meta name=artboard-height content=100> -->",
        "<iframe><meta name=artboard-height content=200></iframe>",
        "<svg><meta name=artboard-height content=300></svg>",
        "<meta name=artboard-height content=760>",
        "<style>main{min-height:100dvh;--size-50vh:0}main::after{content:'20vh'}</style>",
        "<main style='height:100vh'></main>"
    );
    assert_eq!(artboard_height_meta(html), Some(760));
    assert_eq!(
        artboard_height_meta("<meta name=artboard-height content=99999>"),
        Some(6000)
    );
    assert_eq!(
        artboard_height_meta("<meta name=artboard-height content=0>"),
        Some(1)
    );
    assert_eq!(
        artboard_height_meta("<meta name=artboard-height content=7.6>"),
        None
    );
    assert_eq!(first_screen_height(390), 858);
    assert_eq!(first_screen_height(1280), 1088);
    let document = prepare_html(html, "", Some("light")).unwrap();
    assert!(
        document.contains("<style data-pandacode-tokens>:root{--pandacode-vh:7.6px!important}\n")
    );
    assert!(document.contains("min-height:calc(100 * var(--pandacode-vh))"));
    assert!(document.contains("style=\"height:calc(100 * var(--pandacode-vh))\""));
    assert!(document.contains("--size-50vh:0"));
    assert!(document.contains("content:'20vh'"));
}

#[test]
#[ignore = "Requires an installed Chrome/Chromium"]
fn declared_viewport_height_keeps_the_section_below_a_vh_hero() {
    let html = concat!(
        "<meta name=artboard-height content=760>",
        "<style>body{margin:0}main{height:100vh;background:red}section{height:240px;background:blue}</style>",
        "<main></main><section></section>"
    );
    let (png, _) = render_artboard_png(html, "", Some("light"), Some(390)).unwrap();
    let png = image::load_from_memory(&png).unwrap().into_rgb8();
    assert_eq!(png.dimensions(), (390, 1000));
    assert_eq!(png.get_pixel(20, 759).0, [255, 0, 0]);
    assert_eq!(png.get_pixel(20, 760).0, [0, 0, 255]);
}

#[test]
fn phantom_raw_text_meta_cannot_set_the_native_theme() {
    for tag in [
        "noscript",
        "iframe",
        "noembed",
        "noframes",
        "xmp",
        "plaintext",
    ] {
        let html = format!("<{tag}><meta name=color-scheme content=dark></{tag}>");
        assert!(
            prepare_html(&html, "", None)
                .unwrap()
                .contains("<html data-theme=\"light\""),
            "{tag}"
        );
    }
}

/// A screenshot only reads: it captures under the shared checkout lock, beside another
/// reader, instead of queueing for the exclusive lock. It resolves the stored spelling
/// under that same hold.
#[test]
fn screenshot_capture_shares_the_checkout_lock_with_other_readers() {
    use std::sync::mpsc;
    use std::time::Duration;
    let dir = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
    fs::create_dir(&dir.0).unwrap();
    super::super::write_ui(&dir.0, "home", "<p>Home</p>", None).unwrap();
    let root = dir.0.as_path();
    let (captured_tx, captured_rx) = mpsc::channel();
    let (inside_tx, inside_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            super::super::with_checkout_read_lock(root, || {
                inside_tx.send(()).unwrap();
                Ok(captured_rx.recv_timeout(Duration::from_secs(20)))
            })
            .unwrap()
        });
        inside_rx.recv().unwrap();
        let capturer = scope.spawn(move || {
            let captured = capture_agent_snapshot(root, " Home ", CaptureOptions::default());
            let _ = captured_tx.send(captured.is_ok());
            captured
        });
        assert_eq!(
            reader.join().unwrap(),
            Ok(true),
            "the screenshot capture waited for the exclusive lock"
        );
        let (name, html, _, _) = capturer.join().unwrap().unwrap();
        assert_eq!(name, "home.html");
        assert_eq!(html, "<p>Home</p>");
    });
}
