//! Studio round fixes: CSS loaders, canonical compiler, recovery, resizes, drags and patches.
use super::*;

#[test]
fn round6_rules_only_revision_detects_stale_save() {
    let t = checkout();
    fs::create_dir_all(t.0.join(DIR)).unwrap();
    let path = t.0.join(DIR).join("system.md");
    fs::write(&path, "Original rules").unwrap();
    let first = system_read(&t.0).unwrap();
    assert!(first.has_system);
    assert!(first.modified > 0);
    fs::write(&path, "Updated rules").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1234567890))
        .unwrap();
    assert_ne!(system_read(&t.0).unwrap().modified, first.modified);
    assert!(
        system_save_checked(&t.0, first.tokens, "Stale", Some(first.modified))
            .unwrap_err()
            .contains("conflict")
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "Updated rules");
    assert!(!t.0.join(DIR).join("tokens.json").exists());
}


#[test]
fn round6_color_cycle_walk_handles_6000_links_on_blocking_stack() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let mut tokens = DesignTokens::default();
            tokens
                .colors
                .light
                .insert("bg".into(), "var(--link-0)".into());
            for i in 0..6000 {
                tokens
                    .extra
                    .insert(format!("link-{i}"), format!("var(--link-{})", i + 1));
            }
            tokens.extra.insert("link-6000".into(), "#123456".into());
            remove_extracted_color_cycles(&mut tokens);
            assert_eq!(tokens.colors.light["bg"], "var(--link-0)");
            tokens
                .extra
                .insert("link-6000".into(), "var(--link-3000)".into());
            remove_extracted_color_cycles(&mut tokens);
            assert_eq!(
                tokens.colors.light["bg"],
                DesignTokens::default().colors.light["bg"]
            );
        })
        .unwrap()
        .join()
        .unwrap();
}


#[test]
fn round6_canonical_compiler_golden_matches_typescript_and_benchmark() {
    // Canonical parity fixture: also evaluated with the TS and benchmark compilers.
    let tokens = DesignTokens {
        extra: map(&[
            ("BG", "#111111"),
            ("DEFAULT", "#222222"),
            ("XMLHttp", "1px"),
            ("0_5", "2px"),
            ("dark.ds-card", "#222222"),
        ]),
        ..DesignTokens::default()
    };
    let expected = r##":root {
  --font-body: system-ui, sans-serif;
  --font-display: Georgia, serif;
  --font-mono: ui-monospace, monospace;
  --text-2xl: 72px;
  --text-base: 16px;
  --text-lg: 24px;
  --text-md: 18px;
  --text-sm: 14px;
  --text-xl: 48px;
  --text-xs: 12px;
  --space-1: 4px;
  --space-10: 40px;
  --space-2: 8px;
  --space-3: 12px;
  --space-4: 16px;
  --space-5: 20px;
  --space-6: 24px;
  --space-7: 28px;
  --space-8: 32px;
  --space-9: 36px;
  --radius-full: 999px;
  --radius-lg: 20px;
  --radius-md: 12px;
  --radius-sm: 6px;
  --shadow-card: 0 2px 12px rgb(0 0 0 / 0.06);
  --shadow-raised: 0 8px 28px rgb(0 0 0 / 0.12);
  --0_5: 2px;
  --BG: #111111;
  --DEFAULT: #222222;
  --XMLHttp: 1px;
  --color-accent: #24634d;
  --color-bg: #faf9f6;
  --color-border: #dedfd8;
  --color-danger: #b03535;
  --color-on-accent: #ffffff;
  --color-success: #237345;
  --color-surface: #ffffff;
  --color-surface-raised: #f2f1ec;
  --color-text: #202420;
  --color-text-muted: #5b625b;
  --color-warning: #805c12;
}
[data-theme="light"] {
  --color-accent: #24634d;
  --color-bg: #faf9f6;
  --color-border: #dedfd8;
  --color-danger: #b03535;
  --color-on-accent: #ffffff;
  --color-success: #237345;
  --color-surface: #ffffff;
  --color-surface-raised: #f2f1ec;
  --color-text: #202420;
  --color-text-muted: #5b625b;
  --color-warning: #805c12;
}
[data-theme="dark"] {
  --color-accent: #a5d8bb;
  --color-bg: #171c19;
  --color-border: #3c4940;
  --color-danger: #f29b9b;
  --color-on-accent: #17281f;
  --color-success: #86d6a1;
  --color-surface: #222a25;
  --color-surface-raised: #2d3831;
  --color-text: #f2f3ed;
  --color-text-muted: #b1bdb3;
  --color-warning: #edc878;
  --ds-card: #222222;
}
"##;
    assert_eq!(
        compile_tokens(&tokens).unwrap().as_bytes(),
        expected.as_bytes()
    );
}


#[test]
fn round5_create_only_never_overwrites_concurrent_artboards() {
    let t = checkout();
    let results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..6)
            .map(|_| {
                let root = &t.0;
                scope.spawn(move || {
                    write_ui_checked(root, "home", "First", None, Some(true), None, None)
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        write_ui_checked(&t.0, "home.html", "Stale", None, Some(true), None, None)
            .unwrap_err()
            .contains("already exists")
    );
    assert_eq!(read(&t.0, "home").unwrap(), "First");
    write_ui_checked(&t.0, "home", "Updated", None, None, None, None).unwrap();
    assert_eq!(read(&t.0, "home").unwrap(), "Updated");
}

#[cfg(unix)]
#[test]
fn round5_recovery_still_refuses_linked_auxiliary_files() {
    let t = checkout();
    write(&t.0, "home", "Keep").unwrap();
    let target = t.0.join("outside.json");
    fs::write(&target, "{corrupt").unwrap();
    for file in ["canvas.json", "comments.json"] {
        let path = t.0.join(DIR).join(file);
        for hardlink in [false, true] {
            if hardlink {
                fs::hard_link(&target, &path).unwrap();
            } else {
                std::os::unix::fs::symlink(&target, &path).unwrap();
            }
            assert!(tool(&t.0, "pandacode_design_list", &json!({})).is_err());
            assert!(delete(&t.0, "home").is_err());
            if file == "canvas.json" {
                assert!(canvas_save_delta(&t.0, &BTreeMap::new()).is_err());
            }
            assert_eq!(read(&t.0, "home").unwrap(), "Keep");
            fs::remove_file(&path).unwrap();
        }
    }
    assert_eq!(fs::read_to_string(target).unwrap(), "{corrupt");
}

#[test]
fn round5_list_recovers_corrupt_auxiliary_json() {
    let t = checkout();
    write(&t.0, "home", "<p>home</p>").unwrap();
    for file in ["canvas.json", "comments.json"] {
        fs::write(t.0.join(DIR).join(file), "{broken").unwrap();
    }
    let result = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(result["artboards"].as_array().unwrap().len(), 1);
    assert_eq!(result["openComments"], 0);
    assert_eq!(result["warnings"].as_array().unwrap().len(), 2);
}

#[test]
fn round5_tailwind_tuples_fractional_keys_and_unsafe_radius() {
    let t = checkout();
    fs::write(t.0.join("tailwind.config.ts"), r#"export default { theme: { fontSize: { sm: ['0.875rem', { lineHeight: '1.25rem' }], lg: ['1.25rem', '1.75rem'] }, spacing: { '2': '8px', '1/2': '50%' }, borderRadius: { card: '12px', badRadius: 'url(https://evil.test)' } } }"#).unwrap();
    let system = extract_system_from_repo(&t.0).unwrap();
    assert_eq!(system.tokens.type_scale["sm"], "0.875rem");
    assert_eq!(system.tokens.type_scale["lg"], "1.25rem");
    assert!(!system.tokens_css.contains("--text-line-height"));
    assert_eq!(system.tokens.space["2"], "8px");
    assert!(!system.tokens_css.contains("evil.test"));
    assert_eq!(system.tokens.radius["card"], "12px");
}

#[test]
fn first_resize_persists_auto_arranged_origin() {
    let t = checkout();
    write(&t.0, "phone", "").unwrap();
    let updates =
        serde_json::from_value(json!({"phone.html":{"width":600,"defaultX":1380,"defaultY":0}}))
            .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let placement = &canvas_read(&t.0).unwrap().boards["phone.html"];
    assert_eq!(
        (placement.x, placement.y, placement.width),
        (1380.0, 0.0, Some(600.0))
    );
}


#[test]
fn resize_defaults_preserve_a_concurrent_move() {
    let t = checkout();
    write(&t.0, "phone", "").unwrap();
    let moved = serde_json::from_value(json!({"phone.html":{"x":500,"y":300}})).unwrap();
    canvas_save_delta(&t.0, &moved).unwrap();
    let resized =
        serde_json::from_value(json!({"phone.html":{"width":600,"defaultX":1380,"defaultY":0}}))
            .unwrap();
    canvas_save_delta(&t.0, &resized).unwrap();
    let placement = &canvas_read(&t.0).unwrap().boards["phone.html"];
    assert_eq!(
        (placement.x, placement.y, placement.width),
        (500.0, 300.0, Some(600.0))
    );
}


#[test]
fn round12_drag_preserves_agent_fields() {
    let t = checkout();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"hero","html":"Hero","theme":"dark","group":"Core","width":390}),
    )
    .unwrap();
    let updates = serde_json::from_value(json!({"hero.html":{"x":400,"y":50}})).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    let placement = &canvas.boards["hero.html"];
    assert_eq!((placement.x, placement.y), (400.0, 50.0));
    assert_eq!(placement.group.as_deref(), Some("Core"));
    assert!(matches!(placement.theme, Some(BoardTheme::Dark)));
    assert_eq!(placement.width, Some(390.0));

    let updates =
        serde_json::from_value(json!({"hero.html":{"width":null,"group":null,"theme":null}}))
            .unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    let canvas = canvas_read(&t.0).unwrap();
    let placement = &canvas.boards["hero.html"];
    assert_eq!((placement.x, placement.y), (400.0, 50.0));
    assert!(placement.width.is_none() && placement.group.is_none() && placement.theme.is_none());
}


#[test]
fn round12_stale_drag_does_not_resurrect_deleted_artboard() {
    let t = checkout();
    tool(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"hero","html":"Hero","width":390}),
    )
    .unwrap();
    assert!(canvas_read(&t.0).unwrap().boards.contains_key("hero.html"));
    delete(&t.0, "hero.html").unwrap();
    let updates = serde_json::from_value(json!({"hero.html":{"x":200,"y":20}})).unwrap();
    canvas_save_delta(&t.0, &updates).unwrap();
    assert!(!canvas_read(&t.0).unwrap().boards.contains_key("hero.html"));
}


#[test]
fn round12_oversized_compiled_css_recovers_on_read() {
    let t = checkout();
    let mut tokens = DesignTokens::default();
    for i in 0..100 {
        tokens
            .colors
            .light
            .insert(format!("sample-{i}"), "a".repeat(1500));
    }
    let json = serde_json::to_vec(&tokens).unwrap();
    assert!(json.len() < MAX_SYSTEM as usize);
    assert_eq!(
        compile_tokens(&tokens).unwrap_err(),
        "Compiled design system is too large."
    );
    assert_eq!(
        system_save(&t.0, tokens, "").unwrap_err(),
        "Compiled design system is too large."
    );

    fs::create_dir_all(t.0.join(DIR)).unwrap();
    fs::write(t.0.join(DIR).join("tokens.json"), json).unwrap();
    let system = system_read(&t.0).unwrap();
    assert!(system.has_system);
    assert_eq!(
        system.tokens_css,
        compile_tokens(&DesignTokens::default()).unwrap()
    );
    assert!(system.tokens_css.len() <= MAX_SYSTEM as usize);
    assert!(system
        .warning
        .unwrap()
        .contains("Compiled design system is too large."));
}


#[test]
fn studio_mutations_serialize_checkout_aliases_and_resolves() {
    let t = checkout();
    let all: Vec<_> = (0..16).map(|i| comment(&format!("c{i}"))).collect();
    write(&t.0, "home.html", "").unwrap();
    save_comments(&t.0, &all).unwrap();
    std::thread::scope(|scope| {
        for i in 0..16 {
            let root = t.0.join(".");
            scope.spawn(move || resolve(&root, &format!("c{i}"), None).unwrap());
        }
    });
    assert!(comments(&t.0)
        .unwrap()
        .iter()
        .all(|c| c.status == Status::Resolved));
    std::thread::scope(|scope| {
        for i in 0..12 {
            let root = &t.0;
            scope.spawn(move || {
                tool(
                    root,
                    "pandacode_design_write",
                    &json!({"name":format!("board{i}"),"html":"<p>Hi</p>","width":390}),
                )
                .unwrap()
            });
        }
    });
    let canvas = canvas_read(&t.0).unwrap();
    assert_eq!(canvas.boards.len(), 13);
    assert_eq!(canvas.boards["home.html"].x, 0.0);
    let slots: std::collections::BTreeSet<_> = canvas
        .boards
        .values()
        .map(|b| (b.x as u64, b.y as u64))
        .collect();
    assert_eq!(
        slots.len(),
        13,
        "parallel placements must have different positions"
    );
    let rows: std::collections::BTreeSet<_> = slots.iter().map(|&(_, y)| y).collect();
    assert_eq!(rows.len(), 4, "13 boards wrap into rows of 4");
    let other = checkout();
    let (send, recv) = std::sync::mpsc::channel();
    let mut worker = None;
    with_checkout_lock(&t.0, || {
        let root = t.0.join(".");
        worker = Some(std::thread::spawn(move || {
            with_checkout_lock(&root, || {
                send.send(()).unwrap();
                Ok(())
            })
            .unwrap()
        }));
        assert!(recv
            .recv_timeout(std::time::Duration::from_millis(30))
            .is_err());
        write(&other.0, "independent", "ok").unwrap();
        Ok(())
    })
    .unwrap();
    recv.recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    worker.unwrap().join().unwrap();
}


#[test]
fn round10_artboard_revision_tracks_sub_millisecond_mtime_and_length() {
    let revisions = [
        fingerprint_with_metadata(1_000_001, 10, b"0123456789"),
        fingerprint_with_metadata(1_000_002, 10, b"0123456789"),
        fingerprint_with_metadata(1_000_001, 11, b"0123456789"),
    ]
    .map(js_revision);
    assert!(revisions
        .iter()
        .all(|&revision| (1..=(1u64 << 53) - 1).contains(&revision)));
    assert_ne!(revisions[0], revisions[1]);
    assert_ne!(revisions[0], revisions[2]);
}


#[test]
fn round10_rapid_artboard_rewrites_reject_stale_revision() {
    let t = checkout();
    let first = write(&t.0, "home", "before").unwrap();
    let second = write_ui(&t.0, "home", "edited", Some(first.modified)).unwrap();
    assert_ne!(first.modified, second.modified);
    assert_eq!(list(&t.0).unwrap()[0].modified, second.modified);
    assert!(write_ui(&t.0, "home", "stale!", Some(first.modified))
        .unwrap_err()
        .starts_with("Artboard conflict:"));
    assert_eq!(read(&t.0, "home").unwrap(), "edited");
}


#[test]
fn studio_optimistic_writes_reject_all_but_one_concurrent_editor() {
    let t = checkout();
    let saved = write(&t.0, "home", "before").unwrap();
    let results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let root = &t.0;
                scope.spawn(move || write_ui(root, "home", "after", Some(saved.modified)))
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_ne!(list(&t.0).unwrap()[0].modified, saved.modified);
}


#[test]
fn studio_defaults_match_the_canonical_frontend_set() {
    let expected = json!({
        "name":"Studio foundations","version":1,
        "fonts":{"display":"Georgia, serif","body":"system-ui, sans-serif","mono":"ui-monospace, monospace"},
        "colors":{
            "light":{"bg":"#faf9f6","surface":"#ffffff","surfaceRaised":"#f2f1ec","border":"#dedfd8","text":"#202420","textMuted":"#5b625b","accent":"#24634d","onAccent":"#ffffff","success":"#237345","warning":"#805c12","danger":"#b03535"},
            "dark":{"bg":"#171c19","surface":"#222a25","surfaceRaised":"#2d3831","border":"#3c4940","text":"#f2f3ed","textMuted":"#b1bdb3","accent":"#a5d8bb","onAccent":"#17281f","success":"#86d6a1","warning":"#edc878","danger":"#f29b9b"}
        },
        "typeScale":{"xs":"12px","sm":"14px","base":"16px","md":"18px","lg":"24px","xl":"48px","2xl":"72px"},
        "space":{"1":"4px","2":"8px","3":"12px","4":"16px","5":"20px","6":"24px","7":"28px","8":"32px","9":"36px","10":"40px"},
        "radius":{"sm":"6px","md":"12px","lg":"20px","full":"999px"},
        "shadow":{"card":"0 2px 12px rgb(0 0 0 / 0.06)","raised":"0 8px 28px rgb(0 0 0 / 0.12)"}
    });
    assert_eq!(
        serde_json::to_value(DesignTokens::default()).unwrap(),
        expected
    );
    for (source, normalized) in [
        ("BG", "bg"),
        ("DEFAULT", "default"),
        ("textMuted", "text-muted"),
        ("XMLHttp", "xml-http"),
        ("0.5", "0-5"),
    ] {
        assert_eq!(token_key(source), normalized);
    }
}


#[test]
fn studio_patch_ambiguity_merge_and_doctype_order() {
    let patch = |html: &str, ops: Value| patch_html(html, serde_json::from_value(ops).unwrap());
    let ambiguous = json!([{"action":"replace","find":"x","value":"y"}]);
    assert!(patch("<p>x x</p>", ambiguous)
        .unwrap_err()
        .contains("Ambiguous"));
    assert_eq!(
        patch(
            "<p>x x</p>",
            json!([{"action":"replace","find":"x","value":"y","replaceAll":true}])
        )
        .unwrap(),
        "<p>y y</p>"
    );
    let merged = patch(r#"<p style="padding:4px;color:red;--Case:one;--case:two">x</p>"#,json!([{"action":"set_style","selector":"p","value":"color:blue;font-size:1rem;--Case:three"}])).unwrap();
    assert!(
        merged.contains("padding:4px")
            && merged.contains("color:blue")
            && merged.contains("font-size:1rem")
            && merged.contains("--case:two")
            && merged.contains("--Case:three")
    );
    assert!(!merged.contains("color:red"));
    for html in [
        "<!doctype html><html><p>x</p></html>",
        "<!DOCTYPE html><p>x</p>",
        "<!doctype html><html><head><title>x</title></head><body>x</body></html>",
    ] {
        let out = patch(
            html,
            json!([{"action":"append_css","value":"p{color:red}"}]),
        )
        .unwrap();
        assert!(out.starts_with("<!"));
        assert!(out.find("<style>").unwrap() > out.find('>').unwrap());
        if out.contains("</head>") {
            assert!(out.find("<style>").unwrap() < out.find("</head>").unwrap());
        }
    }
    let description = catalog()
        .into_iter()
        .find(|v| v["name"] == "pandacode_design_write")
        .unwrap();
    for reminder in ["no scripts", "inline/data", "artboard-width"] {
        assert!(description["description"]
            .as_str()
            .unwrap()
            .contains(reminder));
    }
    assert!(
        STUDIO_INSTRUCTIONS.contains("<meta name=\"artboard-width\" content=\"...\">")
            && STUDIO_INSTRUCTIONS.contains("--ds-*")
    );
}


#[test]
fn names_refuse_traversal_and_hidden_files() {
    assert_eq!(artboard_name("home").unwrap(), "home.html");
    assert_eq!(
        artboard_name("v2.home-page_x.html").unwrap(),
        "v2.home-page_x.html"
    );
    for bad in [
        "../x",
        "a/b",
        ".hidden",
        "a..b",
        "",
        "comments.json.",
        "x y",
        "é",
    ] {
        assert!(artboard_name(bad).is_err(), "{bad}");
    }
    assert!(artboard_name(&"a".repeat(65)).is_err());
}
