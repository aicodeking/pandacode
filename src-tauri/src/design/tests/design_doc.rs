use super::*;
use crate::design::design_doc::{
    after_design_doc_validation, blind_design_doc_write_error, read_design_doc_unlocked,
    write_design_doc_unlocked, DESIGN_DOC_CONFLICT, DESIGN_DOC_HIDDEN,
    DESIGN_DOC_PUBLICATION_CONFLICT, DESIGN_DOC_STRIPPED, DESIGN_DOC_UNVERIFIED_CONFLICT,
    MAX_DESIGN_DOC, MAX_DESIGN_DOC_SNAPSHOT,
};
#[cfg(unix)]
use crate::design::design_doc::{write_design_doc_unlocked_at, DESIGN_DOC_STAGE_PREFIX};
use crate::design::ipc::design_system_save_unlocked;

fn valid_design_doc() -> &'static str {
    "# Brand Design Philosophy\n\
     \n\
     Our product follows a calm, editorial aesthetic direction rooted in high signal and \
     restraint. Every surface communicates clear rationale, deliberate voice, and purposeful \
     hierarchy so complex engineering workflows feel approachable rather than cluttered.\n\
     \n\
     ## Visual Foundations & Tokens\n\
     \n\
     Use semantic color tokens across light and dark themes with a disciplined neutral palette \
     and a single accent. Typography relies on a tight type scale paired with a 4px spacing \
     grid, crisp hairline surfaces, and subtle elevation shadows.\n\
     \n\
     ## Components, Layout & Accessibility\n\
     \n\
     Build responsive layouts on a 12-column grid with consistent component states (default, \
     hover, focus, disabled). Interactions use short critically damped motion and maintain at \
     least 4.5:1 WCAG contrast for accessibility across every interactive pattern.\n"
}

#[test]
fn design_doc_publication_preserves_concurrent_creation_and_replacements() {
    const CONCURRENT: &str = "# Concurrent DESIGN.md edit\n";
    for initial in [None, Some(valid_design_doc().as_bytes()), Some(&[0xff][..])] {
        let t = checkout();
        let path = t.0.join("DESIGN.md");
        if let Some(bytes) = initial {
            fs::write(&path, bytes).unwrap();
        }
        let snapshot = read_design_doc(&t.0).unwrap();
        let replacement = t.0.join("replacement.md");
        fs::write(&replacement, CONCURRENT).unwrap();
        let target = path.clone();
        with_checkout_lock(&t.0, || {
            after_design_doc_validation(move || fs::rename(replacement, target).unwrap());
            let error = write_design_doc_unlocked(
                &t.0,
                valid_design_doc(),
                snapshot.exists.then_some(snapshot.modified),
                true,
                snapshot.unverified,
            )
            .unwrap_err();
            assert_eq!(error, DESIGN_DOC_PUBLICATION_CONFLICT);
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), CONCURRENT);
    }
}

#[test]
fn design_doc_create_read_update_and_cas_checks() {
    let t = checkout();
    let initial = read_design_doc(&t.0).unwrap();
    assert!(!initial.exists);
    assert!(!initial.valid);
    assert!(!initial.unverified);
    assert_eq!(initial.modified, 0);
    assert!(initial.content.is_empty());
    assert!(initial.warning.is_none());

    // Passing a non-zero expected_modified when DESIGN.md does not exist fails.
    let err = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(42), true, false)
    })
    .unwrap_err();
    assert_eq!(err, DESIGN_DOC_CONFLICT);

    // Passing repair_unverified = true when DESIGN.md is absent fails with conflict.
    let repair_absent = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), None, false, true)
    })
    .unwrap_err();
    assert_eq!(repair_absent, DESIGN_DOC_CONFLICT);

    // Creating a new DESIGN.md succeeds without expected_modified.
    let created = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), None, true, false)
    })
    .unwrap();
    assert!(created.exists);
    assert!(created.valid);
    assert!(!created.unverified);
    assert!(created.modified > 0);
    assert!(created.missing.is_empty());
    assert_eq!(created.content, valid_design_doc());

    // Re-reading returns the exact same revision and content.
    let read_back = read_design_doc(&t.0).unwrap();
    assert_eq!(read_back, created);

    // Blind overwrite with require_expected_on_overwrite = true is refused naming the revision.
    let blind_err = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), None, true, false)
    })
    .unwrap_err();
    assert_eq!(blind_err, blind_design_doc_write_error(created.modified));

    // repair_unverified = true on a verified DESIGN.md is refused with DESIGN_DOC_CONFLICT.
    for expected in [None, Some(0), Some(created.modified)] {
        let repair_err = with_checkout_lock(&t.0, || {
            write_design_doc_unlocked(&t.0, valid_design_doc(), expected, false, true)
        })
        .unwrap_err();
        assert_eq!(repair_err, DESIGN_DOC_CONFLICT);
    }

    // Stale CAS revision is refused.
    let stale_err = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(
            &t.0,
            valid_design_doc(),
            Some(created.modified + 1),
            true,
            false,
        )
    })
    .unwrap_err();
    assert_eq!(stale_err, DESIGN_DOC_CONFLICT);

    // Matching CAS revision updates DESIGN.md and advances modified.
    let updated_text = format!("{}\n### Motion Notes\n\nKeep transitions subtle.\n", valid_design_doc());
    let updated = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, &updated_text, Some(created.modified), true, false)
    })
    .unwrap();
    assert!(updated.exists);
    assert!(updated.valid);
    assert_ne!(updated.modified, created.modified);
    assert_eq!(updated.content, updated_text);
    assert_eq!(read_design_doc(&t.0).unwrap().modified, updated.modified);

    // Studio saves (require_expected_on_overwrite = false) may omit expected_modified.
    let studio_updated = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), None, false, false)
    })
    .unwrap();
    assert_ne!(studio_updated.modified, updated.modified);
}

#[test]
fn design_doc_unverified_oversized_and_non_utf8_recovery() {
    let t = checkout();
    let doc_path = t.0.join(DESIGN_DOC_FILE);

    let assert_refused_without_repair = |expected_values: &[Option<u64>]| {
        for &expected in expected_values {
            for require_expected in [false, true] {
                let err = with_checkout_lock(&t.0, || {
                    write_design_doc_unlocked(
                        &t.0,
                        valid_design_doc(),
                        expected,
                        require_expected,
                        false,
                    )
                })
                .unwrap_err();
                assert_eq!(
                    err, DESIGN_DOC_UNVERIFIED_CONFLICT,
                    "expected={expected:?} require_expected={require_expected}"
                );
            }
        }
        // Agent tool write must never silently overwrite an unverified DESIGN.md.
        let tool_err = tool(
            &t.0,
            "pandacode_design_system",
            &json!({"action": "write", "designDoc": valid_design_doc()}),
        )
        .unwrap_err();
        assert_eq!(tool_err, DESIGN_DOC_UNVERIFIED_CONFLICT);
        let tool_zero_err = tool(
            &t.0,
            "pandacode_design_system",
            &json!({"action": "write", "designDoc": valid_design_doc(), "expected_design_doc_modified": 0}),
        )
        .unwrap_err();
        assert_eq!(tool_zero_err, DESIGN_DOC_UNVERIFIED_CONFLICT);
    };

    // 1. Oversized within snapshot cap (256 KiB < len <= 512 KiB): unverified with modified == 0.
    let medium_oversized = "a".repeat(MAX_DESIGN_DOC as usize + 128);
    fs::write(&doc_path, &medium_oversized).unwrap();
    let snap = read_design_doc(&t.0).unwrap();
    assert!(snap.exists);
    assert!(snap.unverified);
    assert!(!snap.valid);
    assert!(snap.content.is_empty());
    assert_eq!(snap.modified, 0);
    let warn = snap.warning.as_deref().unwrap();
    assert_clean_warning(warn, &["aaaa"]);
    assert!(warn.contains("256 KiB"), "{warn}");

    // Without repair_unverified, ALL writes (None, Some(0), non-zero) are refused.
    assert_refused_without_repair(&[None, Some(0), Some(1), Some(42)]);

    // repair_unverified = true with a non-zero expected_modified is refused with DESIGN_DOC_CONFLICT.
    let bad_repair = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(42), false, true)
    })
    .unwrap_err();
    assert_eq!(bad_repair, DESIGN_DOC_CONFLICT);

    // Explicit repair_unverified = true echoing Some(snap.modified) (Some(0)) succeeds.
    let recovered = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(snap.modified), false, true)
    })
    .unwrap();
    assert!(recovered.exists && !recovered.unverified && recovered.valid);

    // 2. Huge file (> MAX_DESIGN_DOC_SNAPSHOT = 512 KiB): bounded without OOM, modified = 0.
    let huge = vec![b'b'; MAX_DESIGN_DOC_SNAPSHOT as usize + 64];
    fs::write(&doc_path, &huge).unwrap();
    let snap = read_design_doc(&t.0).unwrap();
    assert!(snap.exists && snap.unverified && snap.modified == 0);
    assert!(snap.warning.as_deref().unwrap().contains("256 KiB"));
    assert_refused_without_repair(&[None, Some(0), Some(99)]);
    // Explicit repair_unverified = true with Some(0) succeeds.
    let recovered = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(snap.modified), false, true)
    })
    .unwrap();
    assert!(recovered.valid && !recovered.unverified);

    // 3. Invalid UTF-8 file: returns unverified with modified == 0 and fixed warning.
    fs::write(&doc_path, [0xff, 0xfe, 0xfd, b'S', b'E', b'C', b'R', b'E', b'T']).unwrap();
    let snap = read_design_doc(&t.0).unwrap();
    assert!(snap.exists && snap.unverified && !snap.valid && snap.modified == 0);
    let warn = snap.warning.as_deref().unwrap();
    assert_clean_warning(warn, &["SECRET"]);
    assert_refused_without_repair(&[None, Some(0), Some(1)]);
    let recovered = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(snap.modified), false, true)
    })
    .unwrap();
    assert!(recovered.valid);

    // 3b. NUL byte in file: returns unverified with modified == 0 and recovers via repair.
    fs::write(&doc_path, format!("{}\0binary", valid_design_doc())).unwrap();
    let snap = read_design_doc(&t.0).unwrap();
    assert!(snap.exists && snap.unverified && !snap.valid && snap.modified == 0);
    assert!(snap.warning.as_deref().unwrap().contains("NUL"));
    assert_refused_without_repair(&[None, Some(0), Some(1)]);
    let recovered = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(snap.modified), false, true)
    })
    .unwrap();
    assert!(recovered.valid && !recovered.unverified);

    // 4. Unreadable (chmod 000) regular file on Unix: returns unverified and recovers via repair.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&doc_path, fs::Permissions::from_mode(0o000)).unwrap();
        let snap = read_design_doc(&t.0).unwrap();
        assert!(snap.exists && snap.unverified && snap.modified == 0);
        assert!(snap.warning.is_some());
        assert_refused_without_repair(&[None, Some(0)]);
        let recovered = with_checkout_lock(&t.0, || {
            write_design_doc_unlocked(&t.0, valid_design_doc(), Some(0), false, true)
        })
        .unwrap();
        assert!(recovered.valid && !recovered.unverified);
    }

    // 5. IPC design_system_save_unlocked keeps repair_design_doc_unverified independent of tokens repair.
    let sys = system_save(&t.0, DesignTokens::default(), "Verified rules").unwrap();
    fs::write(&doc_path, [0xff, 0xfe, 0xfd]).unwrap();
    let unverified_sys = system_read(&t.0).unwrap();
    assert!(unverified_sys.has_design_doc);
    assert!(unverified_sys.design_doc_unverified);
    assert!(unverified_sys.design_doc.is_none());
    assert!(unverified_sys.design_doc_warning.is_some());
    assert!(read_design_doc(&t.0).unwrap().unverified);
    let refused_ipc = with_checkout_lock(&t.0, || {
        design_system_save_unlocked(
            &t.0,
            DesignTokens::default(),
            "Should not save",
            Some(sys.modified),
            false,
            Some(valid_design_doc()),
            None,
            false,
        )
    })
    .unwrap_err();
    assert_eq!(refused_ipc, DESIGN_DOC_UNVERIFIED_CONFLICT);
    assert_eq!(system_read(&t.0).unwrap().rules, "Verified rules");

    let repaired_ipc = with_checkout_lock(&t.0, || {
        design_system_save_unlocked(
            &t.0,
            DesignTokens::default(),
            "Repaired doc alongside verified tokens",
            Some(sys.modified),
            false,
            Some(valid_design_doc()),
            Some(0),
            true,
        )
    })
    .unwrap();
    assert_eq!(repaired_ipc.rules, "Repaired doc alongside verified tokens");
    assert!(repaired_ipc.has_design_doc && repaired_ipc.design_doc_valid);
    assert!(!read_design_doc(&t.0).unwrap().unverified);
}

#[cfg(unix)]
#[test]
fn design_doc_refuses_symlinks_hardlinks_and_directories() {
    let t = checkout();
    let outside = checkout();
    let secret = outside.0.join("secret.txt");
    fs::write(&secret, "TOP SECRET CONTENT").unwrap();
    let doc_path = t.0.join(DESIGN_DOC_FILE);

    // Symlink: both read and write fail closed.
    std::os::unix::fs::symlink(&secret, &doc_path).unwrap();
    assert_eq!(read_design_doc(&t.0).unwrap_err(), NOT_REGULAR);
    assert_eq!(
        with_checkout_lock(&t.0, || {
            write_design_doc_unlocked(&t.0, valid_design_doc(), None, false, false)
        })
        .unwrap_err(),
        NOT_REGULAR
    );
    assert_eq!(fs::read_to_string(&secret).unwrap(), "TOP SECRET CONTENT");
    fs::remove_file(&doc_path).unwrap();

    // Hardlink: both read and write fail closed.
    fs::hard_link(&secret, &doc_path).unwrap();
    assert_eq!(read_design_doc(&t.0).unwrap_err(), HARD_LINKED);
    assert_eq!(
        with_checkout_lock(&t.0, || {
            write_design_doc_unlocked(&t.0, valid_design_doc(), None, false, false)
        })
        .unwrap_err(),
        HARD_LINKED
    );
    assert_eq!(fs::read_to_string(&secret).unwrap(), "TOP SECRET CONTENT");
    fs::remove_file(&doc_path).unwrap();

    // Directory named DESIGN.md: fails closed.
    fs::create_dir(&doc_path).unwrap();
    assert_eq!(read_design_doc(&t.0).unwrap_err(), NOT_REGULAR);
    fs::remove_dir(&doc_path).unwrap();
}

#[test]
fn design_doc_hidden_characters_refused_on_write_and_stripped_on_external_read() {
    let t = checkout();

    // Hidden characters refused on write.
    for bad in [
        format!("{}\u{202E}hidden", valid_design_doc()),
        format!("{}\u{200B}zwsp", valid_design_doc()),
        format!("{}\u{E0041}tag", valid_design_doc()),
    ] {
        let err = with_checkout_lock(&t.0, || {
            write_design_doc_unlocked(&t.0, &bad, None, true, false)
        })
        .unwrap_err();
        assert_eq!(err, DESIGN_DOC_HIDDEN);
    }

    // NUL byte and oversized refused on write.
    let with_nul = format!("{}\0payload", valid_design_doc());
    assert!(with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, &with_nul, None, true, false)
    })
    .is_err());
    let too_big = "x".repeat(MAX_DESIGN_DOC as usize + 1);
    assert!(with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, &too_big, None, true, false)
    })
    .is_err());

    // External file with hidden characters has them stripped with the exact fixed warning.
    let external = format!("{}\nHidden\u{200B}Text\u{202E}End\n", valid_design_doc());
    fs::write(t.0.join(DESIGN_DOC_FILE), &external).unwrap();
    let snap = read_design_doc(&t.0).unwrap();
    assert!(snap.exists && !snap.unverified && snap.valid);
    assert_eq!(snap.warning.as_deref(), Some(DESIGN_DOC_STRIPPED));
    assert_clean_warning(snap.warning.as_deref().unwrap(), &["Hidden", "End"]);
    assert!(!snap.content.contains('\u{200B}'));
    assert!(!snap.content.contains('\u{202E}'));
    assert!(snap.content.contains("HiddenTextEnd"));

    // system_read reports the warning without marking DESIGN.md unverified, so normal revision-checked
    // saves succeed without repair_design_doc_unverified.
    let sys_snap = system_read(&t.0).unwrap();
    assert!(sys_snap.has_design_doc && !sys_snap.design_doc_unverified);
    assert_eq!(sys_snap.design_doc_warning.as_deref(), Some(DESIGN_DOC_STRIPPED));
    let saved = with_checkout_lock(&t.0, || {
        design_system_save_unlocked(
            &t.0,
            DesignTokens::default(),
            "Clean rules",
            Some(sys_snap.modified),
            false,
            Some(valid_design_doc()),
            Some(sys_snap.design_doc_modified),
            false,
        )
    })
    .unwrap();
    assert!(saved.has_design_doc && !saved.design_doc_unverified && saved.design_doc_warning.is_none());
}

#[test]
fn validate_design_doc_checks_length_headings_and_pillars() {
    // Valid comprehensive spec passes.
    let ok = validate_design_doc(valid_design_doc());
    assert!(ok.valid, "missing: {:?}", ok.missing);
    assert!(ok.missing.is_empty());
    assert_eq!(ok.heading_count, 3);
    assert!(ok.bytes >= 400);

    // Empty fails all five checks.
    let empty = validate_design_doc("   ");
    assert!(!empty.valid);
    assert_eq!(empty.bytes, 0);
    assert_eq!(empty.heading_count, 0);
    assert_eq!(empty.missing.len(), 5);
    assert!(empty
        .missing
        .contains(&"substantive design specification (at least 400 bytes)"));
    assert!(empty
        .missing
        .contains(&"structured sections (at least 3 Markdown headings)"));

    // Too few headings (level 7 heading and #NoSpace do not count).
    let two_headings = format!(
        "# Philosophy & Aesthetic\n\n## Color Palette & Components\n\n####### Too Deep\n\n#NoSpace\n\n{}",
        "Detailed design guidance covering layout, contrast, spacing, and typography. ".repeat(8)
    );
    let v = validate_design_doc(&two_headings);
    assert!(!v.valid);
    assert_eq!(v.heading_count, 2);
    assert_eq!(
        v.missing,
        vec!["structured sections (at least 3 Markdown headings)"]
    );

    // Missing philosophy pillar ("milestone" must not match "tone").
    let no_philosophy = format!(
        "# Visual System\n\n## Color & Typography\n\nMilestone notes for palette, font, spacing, tokens.\n\n## Components & Layout\n\n{}",
        "Responsive grid components, interactive states, motion, and WCAG contrast guidance. ".repeat(6)
    );
    let v = validate_design_doc(&no_philosophy);
    assert!(!v.valid);
    assert_eq!(v.missing.len(), 1);
    assert!(v.missing[0].contains("philosophy"), "{:?}", v.missing);

    // Missing foundations pillar.
    let no_foundations = format!(
        "# Design Philosophy\n\n## Core Principles\n\nClear rationale, voice, and aesthetic direction.\n\n## Components & Interaction\n\n{}",
        "Responsive layout, grid patterns, interactive states, motion, and accessibility checks. ".repeat(6)
    );
    let v = validate_design_doc(&no_foundations);
    assert!(!v.valid);
    assert_eq!(v.missing.len(), 1);
    assert!(v.missing[0].contains("foundations"), "{:?}", v.missing);

    // Missing components pillar ("restate" must not match "state").
    let no_components = format!(
        "# Design Philosophy\n\n## Aesthetic Direction\n\nClear ethos and principles.\n\n## Visual Foundations\n\n{}",
        "We restate our color palette, typography, type scale, font choices, spacing, and elevation tokens. ".repeat(6)
    );
    let v = validate_design_doc(&no_components);
    assert!(!v.valid);
    assert_eq!(v.missing.len(), 1);
    assert!(v.missing[0].contains("components"), "{:?}", v.missing);
}

#[test]
fn validate_design_doc_ignores_html_comments_and_fenced_pillars() {
    for closer in ["-->", ""] {
        let commented = format!("<!--\n{}\n{closer}", valid_design_doc());
        let validation = validate_design_doc(&commented);
        assert!(!validation.valid);
        assert_eq!(validation.heading_count, 0);
        assert_eq!(validation.bytes, 0);
        assert_eq!(validation.missing.len(), 5);
    }

    let hidden = format!(
        "# First\n##### Second\n###### Third\n{}\n<!--\n{}-->\n```html\n{}\n```",
        "Detailed guidance. ".repeat(25),
        valid_design_doc(),
        valid_design_doc(),
    );
    let validation = validate_design_doc(&hidden);
    assert_eq!(validation.heading_count, 3);
    assert_eq!(validation.missing.len(), 3);

    let valid = format!(
        "```html\n<!-- Example without an end marker\n```\n<!-- Draft note\n~~~\n-->\n{}",
        valid_design_doc(),
    );
    assert!(validate_design_doc(&valid).valid);
}

#[test]
fn validate_design_doc_treats_comment_openers_inside_code_spans_as_text() {
    for inline_code in [
        "Avoid `<!--` comments.",
        "Avoid ``the marker `<!--`` in source.",
        "Avoid ``the\nliteral <!-- marker`` in source.",
        "Avoid \\<!-- escaped openers.",
    ] {
        let doc = format!("{inline_code}\n\n{}", valid_design_doc());
        assert!(validate_design_doc(&doc).valid, "{inline_code}");
    }

    for unmatched in ["Avoid ``<!--`", "Avoid `\n\n<!--`", "Avoid `\n# Heading <!--`"] {
        let doc = format!("{unmatched}\n\n{}", valid_design_doc());
        assert!(!validate_design_doc(&doc).valid, "{unmatched}");
    }
}

#[test]
fn validate_design_doc_ignores_headings_and_pillars_in_raw_html_and_indented_code() {
    for (open, close) in [
        ("<pre>", "</pre>"),
        ("   <SCRIPT type=example>", "</script>"),
        ("<style", "</STYLE>"),
        ("<Textarea>", "</tExTaReA>"),
    ] {
        let raw = format!("{open}\n{}\n{close}", valid_design_doc());
        let result = validate_design_doc(&raw);
        assert!(!result.valid, "{open}");
        assert_eq!(result.heading_count, 0);
        assert_eq!(result.missing.len(), 4);
        assert!(validate_design_doc(&format!("{raw}\n{}", valid_design_doc())).valid);
    }

    let indented = format!(
        "# First\n# Second\n# Third\n\n    philosophy\n\tcolor\n\n    component\n    {}",
        "Detailed guidance. ".repeat(25),
    );
    let result = validate_design_doc(&indented);
    assert_eq!(result.heading_count, 3);
    assert_eq!(result.missing.len(), 3);
    let continuation = format!(
        "# First\n# Second\n# Third\n\nDetailed guidance.\n    philosophy, color and components. {}",
        "Detailed guidance. ".repeat(25),
    );
    assert!(validate_design_doc(&continuation).valid);
}

#[test]
fn design_doc_native_route_matches_only_the_checkout_root_name() {
    for path in ["DESIGN.md", "./DESIGN.md", "././Design.md", "design.md"] {
        assert!(is_design_doc_path(path), "{path}");
    }
    for path in ["sub/DESIGN.md", "sub\\DESIGN.md", "../DESIGN.md", "DESIGN.md/", "/DESIGN.md"] {
        assert!(!is_design_doc_path(path), "{path}");
    }
    #[cfg(windows)]
    assert!(is_design_doc_path(".\\./.\\Design.md"));
}

#[test]
fn design_doc_save_leaves_system_files_alone() {
    use crate::design::ipc::design_doc_save_unlocked;

    let t = checkout();
    let saved = with_checkout_lock(&t.0, || {
        design_doc_save_unlocked(&t.0, valid_design_doc(), None, false)
    })
    .unwrap();
    assert!(saved.has_design_doc);
    assert!(saved.design_doc_valid);
    assert_eq!(saved.design_doc.as_deref(), Some(valid_design_doc()));
    assert_eq!(saved.checkout_id.as_deref(), Some(checkout_token(&t.0).unwrap().as_str()));

    let design = t.0.join(DIR);
    assert!(!design.join("tokens.json").exists());
    fs::create_dir_all(&design).unwrap();
    for name in ["tokens.json", "tokens.css", "system.md"] {
        fs::write(design.join(name), b"damaged system file").unwrap();
    }

    let updated = format!("{}\nKeep focus indicators visible.\n", valid_design_doc());
    let result = with_checkout_lock(&t.0, || {
        design_doc_save_unlocked(&t.0, &updated, Some(saved.design_doc_modified), false)
    })
    .unwrap();
    assert_eq!(result.design_doc.as_deref(), Some(updated.as_str()));
    for name in ["tokens.json", "tokens.css", "system.md"] {
        assert_eq!(fs::read(design.join(name)).unwrap(), b"damaged system file");
    }
}

#[test]
fn design_doc_save_rejects_swapped_unverified_repair_target() {
    use crate::design::ipc::design_system_save_reporting_with_hook;

    let t = checkout();
    let path = t.0.join("DESIGN.md");
    let replacement = t.0.join("replacement");
    fs::write(&path, [0xff]).unwrap();
    fs::write(&replacement, [0xfe]).unwrap();
    let (result, committed) = with_checkout_lock(&t.0, || {
        Ok(design_system_save_reporting_with_hook(
            &t.0,
            DesignTokens::default(),
            DEFAULT_RULES,
            None,
            false,
            Some(valid_design_doc()),
            Some(0),
            true,
            || fs::rename(&replacement, &path).unwrap(),
        ))
    })
    .unwrap();
    assert_eq!(result.unwrap_err(), DESIGN_DOC_PUBLICATION_CONFLICT);
    assert!(committed);
    assert_eq!(fs::read(&path).unwrap(), [0xfe]);
}

#[test]
fn design_workspace_summary_reflects_doc_tokens_and_artboards() {
    use sha2::{Digest, Sha256};

    let t = checkout();

    let empty = design_workspace_summary(&t.0).unwrap();
    assert!(!empty.has_design_doc);
    assert!(!empty.design_doc_valid);
    assert_eq!(empty.design_doc_modified, 0);
    assert_eq!(empty.design_doc_content_hash, None);
    assert!(empty.checkout_token.as_ref().is_some_and(|token| !token.is_empty()));
    assert!(empty.design_doc_missing.is_empty());
    assert!(!empty.has_tokens);
    assert_eq!(empty.artboard_count, 0);

    // Write a short/invalid DESIGN.md.
    let short = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, "# Draft\n\nToo short.\n", None, true, false)
    })
    .unwrap();
    let partial = design_workspace_summary(&t.0).unwrap();
    assert!(partial.has_design_doc);
    assert!(!partial.design_doc_valid);
    assert_eq!(partial.design_doc_modified, short.modified);
    assert!(!partial.design_doc_missing.is_empty());
    assert!(!partial.has_tokens);
    assert_eq!(partial.artboard_count, 0);

    // Write valid DESIGN.md, tokens, and two artboards.
    let valid = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), Some(short.modified), true, false)
    })
    .unwrap();
    system_save(&t.0, DesignTokens::default(), DEFAULT_RULES).unwrap();
    let home = write(&t.0, "home", "<h1>Home</h1>").unwrap();
    let foundations = write(&t.0, "foundations", "<h1>Foundations</h1>").unwrap();

    let full = design_workspace_summary(&t.0).unwrap();
    assert!(full.has_design_doc);
    assert!(full.design_doc_valid);
    assert_eq!(full.design_doc_modified, valid.modified);
    assert!(full.design_doc_missing.is_empty());
    assert!(full.has_tokens);
    assert_eq!(full.artboard_count, 2);
    assert_eq!(full.artboard_hashes, vec![
        (foundations.name, format!("{:x}", Sha256::digest(b"<h1>Foundations</h1>"))),
        (home.name, format!("{:x}", Sha256::digest(b"<h1>Home</h1>"))),
    ]);
    assert_eq!(full.checkout_token, empty.checkout_token);

    let board_path = t.0.join(DIR).join("home.html");
    fs::File::options().write(true).open(&board_path).unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)).unwrap();
    let touched = design_workspace_summary(&t.0).unwrap();
    assert_eq!(touched.artboard_hashes, full.artboard_hashes);
    fs::write(board_path, b"<h1>Updated</h1>").unwrap();
    assert_ne!(design_workspace_summary(&t.0).unwrap().artboard_hashes, full.artboard_hashes);
    let hash = format!("{:x}", Sha256::digest(valid_design_doc().as_bytes()));
    assert_eq!(full.design_doc_content_hash.as_deref(), Some(hash.as_str()));

    let path = t.0.join("DESIGN.md");
    fs::OpenOptions::new().write(true).open(&path).unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1_234_567_890))
        .unwrap();
    let touched = design_workspace_summary(&t.0).unwrap();
    assert_ne!(touched.design_doc_modified, full.design_doc_modified);
    assert_eq!(touched.design_doc_content_hash, full.design_doc_content_hash);
    fs::write(path, [0xff]).unwrap();
    assert_eq!(design_workspace_summary(&t.0).unwrap().design_doc_content_hash, None);
}

#[test]
fn design_workspace_summary_requires_verified_compilable_tokens() {
    let t = checkout();
    let design = t.0.join(DIR);
    fs::create_dir_all(&design).unwrap();
    fs::write(design.join("system.md"), "Rules without tokens").unwrap();
    assert!(!design_workspace_summary(&t.0).unwrap().has_tokens);

    let tokens_path = design.join("tokens.json");
    fs::write(&tokens_path, "{ broken json").unwrap();
    assert!(!design_workspace_summary(&t.0).unwrap().has_tokens);

    fs::write(&tokens_path, vec![b' '; MAX_DESIGN_DOC_SNAPSHOT as usize + 1]).unwrap();
    assert!(!design_workspace_summary(&t.0).unwrap().has_tokens);

    let mut tokens = DesignTokens::default();
    tokens.colors.light.insert("accent".into(), "url(example.png)".into());
    fs::write(&tokens_path, serde_json::to_vec(&tokens).unwrap()).unwrap();
    assert!(!design_workspace_summary(&t.0).unwrap().has_tokens);

    system_save(&t.0, DesignTokens::default(), DEFAULT_RULES).unwrap();
    assert!(design_workspace_summary(&t.0).unwrap().has_tokens);
}

#[test]
fn archived_and_completed_tasks_cannot_edit_designs() {
    let t = checkout();
    let store = crate::storage::Store::open(&t.0.join("store.sqlite3")).unwrap();
    let project = store.add_project(&t.0).unwrap();
    let mut session = store.create_session(&project.id, "codex", "default", "ask").unwrap();
    assert!(crate::design::require_design_editable(&session).is_ok());
    session.archived = true;
    assert_eq!(
        crate::design::require_design_editable(&session).unwrap_err(),
        "This thread is archived. Restore it to edit designs."
    );
    session.archived = false;
    session.task_stage = "completed".into();
    assert_eq!(
        crate::design::require_design_editable(&session).unwrap_err(),
        "This thread is completed. Reopen it to edit designs."
    );
}

#[test]
fn studio_tools_enforce_worker_scope_and_read_only_at_commit() {
    use crate::architect::{new_team, TeamConfig, Worker};
    use crate::checkout::checkout_token;
    use crate::design::tools::{
        require_worker_design_scope, tool_unlocked_reporting, with_agent_write_checkout_for_tool,
        READ_ONLY_WORKER,
    };

    let t = checkout();
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&t.0).unwrap();
    let lead = store.create_session(&project.id, "codex", "default", "auto").unwrap();
    let worker = store.create_session(&project.id, "codex", "default", "auto").unwrap();
    let config: TeamConfig = serde_json::from_value(json!({
        "workers": [], "maxParallel": 1, "maxRounds": 1, "maxAssignments": 1,
        "workspace": "shared", "summaryLimit": 1000,
    })).unwrap();
    let mut team = new_team(lead.id.clone(), config);
    team.workers.push(serde_json::from_value::<Worker>(json!({
        "id": "variation", "sessionId": worker.id, "name": "Variation", "profileId": "test",
        "provider": "codex", "model": "default", "status": "running", "assignment": "Design v1",
        "summary": "", "dependsOn": [], "files": [".pandacode/design/v1.html"],
        "attempt": 1, "createdAt": 0, "updatedAt": 0, "design": {"phase": "variation", "round": 1},
    })).unwrap());
    store.db.execute(
        "INSERT INTO architect_workers(parent_session_id, worker_id, session_id) VALUES (?1, ?2, ?3)",
        [&lead.id, &team.workers[0].id, &worker.id],
    ).unwrap();
    let store = std::sync::Mutex::new(store);
    let save_team = |team: &crate::architect::TeamSnapshot| {
        store.lock().unwrap().db.execute(
            "INSERT OR REPLACE INTO architect_teams(session_id, content) VALUES (?1, ?2)",
            [&lead.id, &serde_json::to_string(team).unwrap()],
        ).unwrap();
    };
    save_team(&team);

    let token = checkout_token(&t.0).unwrap();
    let admit = |name, args: &Value| {
        require_worker_design_scope(&store.lock().unwrap(), &worker.id, name, args)
    };
    let run_locked = |name, args: &Value| {
        with_agent_write_checkout_for_tool(&store, &worker.id, &project.id, &t.0, &token, Some((name, args)), |scope| {
            tool_unlocked_reporting(&t.0, name, args, Some(&lead.id), scope, &mut false)
        })
    };
    let write_v1 = json!({"name": "v1", "html": "<h1>Version one</h1>"});
    assert!(admit("pandacode_design_write", &write_v1).is_ok());
    let saved = run_locked("pandacode_design_write", &write_v1).unwrap();
    assert_eq!(saved["saved"]["name"], "v1.html");
    let sibling = run_agent_tool(
        (project.id.clone(), t.0.clone()), &lead.id, "pandacode_design_write",
        &json!({"name": "v2", "html": "<h1>Sibling's board</h1>"}),
    ).unwrap().0;
    let rev = &sibling["saved"]["modified"];
    let other_targets = [
        ("pandacode_design_write", json!({"name": "v2", "html": "<p>Edit</p>", "expected_modified": rev}), ".pandacode/design/v2.html"),
        ("pandacode_design_patch", json!({"name": "v2", "operations": [{"action": "replace", "find": "Sibling", "value": "Changed"}], "expected_modified": rev}), ".pandacode/design/v2.html"),
        ("pandacode_design_delete", json!({"name": "v2", "expected_modified": rev}), ".pandacode/design/v2.html"),
        ("pandacode_design_rename", json!({"name": "v2", "new_name": "v1"}), ".pandacode/design/v2.html"),
        ("pandacode_design_rename", json!({"name": "v1", "new_name": "v2"}), ".pandacode/design/v2.html"),
        ("pandacode_design_system", json!({"action": "write", "design_doc": valid_design_doc()}), "DESIGN.md"),
        ("pandacode_design_system", json!({"action": "write", "tokens": DesignTokens::default()}), ".pandacode/design/tokens.json"),
        ("pandacode_design_system", json!({"action": "write", "rules": "Rules"}), ".pandacode/design/system.md"),
        ("pandacode_design_system", json!({"action": "extract"}), ".pandacode/design/tokens.json"),
        ("pandacode_design_extract", json!({}), ".pandacode/design/tokens.json"),
    ];
    for (name, args, path) in &other_targets {
        let error = admit(name, args).err().unwrap();
        assert!(error.contains(path) && error.contains("scope"), "{name}: {error}");
        assert_eq!(run_locked(name, args).unwrap_err(), error);
    }

    let mut own_comment = comment("one");
    own_comment.artboard = "v1.html".into();
    let mut sibling_comment = comment("two");
    sibling_comment.artboard = "v2.html".into();
    save_comments(&t.0, &[own_comment, sibling_comment]).unwrap();
    let resolve_v1 = json!({"id": "one"});
    let resolve_v2 = json!({"id": "two"});
    assert!(run_locked("pandacode_design_resolve", &resolve_v1).is_ok());
    assert!(run_locked("pandacode_design_resolve", &resolve_v2)
        .unwrap_err().contains(".pandacode/design/v2.html"));

    team.workers[0].files = vec![".PANDACODE\\DESIGN\\comments.json".into()];
    save_team(&team);
    assert!(run_locked("pandacode_design_resolve", &resolve_v2).is_ok());

    team.workers[0].files.clear();
    save_team(&team);
    assert!(admit("pandacode_design_write", &write_v1).err().unwrap().contains("empty file scope"));

    team.workers[0].files.push(".pandacode/design/v1.html".into());
    save_team(&team);
    assert!(admit("pandacode_design_write", &write_v1).is_ok());
    team.workers[0].read_only = true;
    save_team(&team);
    for (name, args) in other_targets.iter().map(|(name, args, _)| (*name, args))
        .chain([("pandacode_design_write", &write_v1), ("pandacode_design_resolve", &resolve_v1)])
    {
        assert_eq!(admit(name, args).err().unwrap(), READ_ONLY_WORKER);
        assert_eq!(run_locked(name, args).unwrap_err(), READ_ONLY_WORKER);
    }
}

#[test]
fn system_and_list_tools_integrate_design_doc_and_ipc_save() {
    let t = checkout();

    // Initially absent in both list and system read.
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(listed["hasDesignDoc"], false);
    assert_eq!(listed["designDocModified"], 0);
    assert_eq!(listed["designDocValid"], false);

    let read = tool(&t.0, "pandacode_design_system", &json!({"action": "read"})).unwrap();
    assert_eq!(read["designDocPath"], DESIGN_DOC_FILE);
    assert!(read.get("hasDesignDoc").is_none());
    assert!(read.get("designDoc").is_none());

    // Write DESIGN.md alone via pandacode_design_system (with camelCase designDoc).
    let write_args = json!({"action": "write", "designDoc": valid_design_doc()});
    validate("pandacode_design_system", &write_args).unwrap();
    let written = tool(&t.0, "pandacode_design_system", &write_args).unwrap();
    assert_eq!(written["designDocPath"], DESIGN_DOC_FILE);
    assert_eq!(written["hasDesignDoc"], true);
    assert_eq!(written["designDocValid"], true);
    assert_eq!(written["designDoc"], valid_design_doc());
    let doc_rev = written["designDocModified"].as_u64().unwrap();
    assert!(doc_rev > 0);
    assert_eq!(written["hasSystem"], false);

    // Blind overwrite of DESIGN.md via tool is refused.
    let blind_err = tool(&t.0, "pandacode_design_system", &write_args).unwrap_err();
    assert_eq!(blind_err, blind_design_doc_write_error(doc_rev));

    // Update via snake_case `design_doc` + camelCase `expectedDesignDocModified` aliases, along with rules.
    let updated_doc = format!("{}\n## Extra Tokens\n\nAccent surface notes.\n", valid_design_doc());
    let alias_args = json!({
        "action": "write",
        "rules": "Custom constitution rules",
        "design_doc": updated_doc,
        "expectedDesignDocModified": doc_rev,
    });
    validate("pandacode_design_system", &alias_args).unwrap();
    let updated = tool(&t.0, "pandacode_design_system", &alias_args).unwrap();
    assert_eq!(updated["hasSystem"], true);
    assert_eq!(updated["rules"], "Custom constitution rules");
    assert_eq!(updated["hasDesignDoc"], true);
    assert_eq!(updated["designDocValid"], true);
    assert_eq!(updated["designDoc"], updated_doc);
    let doc_rev_2 = updated["designDocModified"].as_u64().unwrap();
    assert_ne!(doc_rev_2, doc_rev);

    // pandacode_design_list reports hasDesignDoc, designDocModified, designDocValid.
    let listed = tool(&t.0, "pandacode_design_list", &json!({})).unwrap();
    assert_eq!(listed["hasDesignDoc"], true);
    assert_eq!(listed["designDocModified"], doc_rev_2);
    assert_eq!(listed["designDocValid"], true);

    // IPC design_system_save_unlocked saves DESIGN.md and enforces CAS when supplied.
    let sys_rev = updated["modified"].as_u64().unwrap();
    let conflict = with_checkout_lock(&t.0, || {
        design_system_save_unlocked(
            &t.0,
            DesignTokens::default(),
            "Should not save",
            Some(sys_rev),
            false,
            Some(valid_design_doc()),
            Some(doc_rev), // stale!
            false,
        )
    })
    .unwrap_err();
    assert_eq!(conflict, DESIGN_DOC_CONFLICT);
    // Because pre-validation ran before writing tokens/rules, rules were not modified.
    assert_eq!(system_read(&t.0).unwrap().rules, "Custom constitution rules");

    let saved_ipc = with_checkout_lock(&t.0, || {
        design_system_save_unlocked(
            &t.0,
            DesignTokens::default(),
            "Saved with doc",
            Some(sys_rev),
            false,
            Some(valid_design_doc()),
            Some(doc_rev_2),
            false,
        )
    })
    .unwrap();
    assert_eq!(saved_ipc.rules, "Saved with doc");
    assert!(saved_ipc.has_design_doc);
    assert!(saved_ipc.design_doc_valid);
    assert_eq!(saved_ipc.design_doc.as_deref(), Some(valid_design_doc()));
    assert_ne!(saved_ipc.design_doc_modified, doc_rev_2);
    assert_eq!(
        with_checkout_lock(&t.0, || read_design_doc_unlocked(&t.0))
            .unwrap()
            .modified,
        saved_ipc.design_doc_modified
    );

    // Empty system write error mentions tokens, rules, and designDoc.
    let empty_err = tool(&t.0, "pandacode_design_system", &json!({"action": "write"})).unwrap_err();
    assert_eq!(empty_err, SYSTEM_WRITE_NEEDS_CONTENT);
    assert!(empty_err.contains("tokens") && empty_err.contains("rules") && empty_err.contains("designDoc"), "{empty_err}");
}

#[cfg(unix)]
#[test]
fn sweep_cleans_stale_design_doc_stage_dirs_in_checkout_root() {
    use std::os::unix::fs::PermissionsExt;

    let t = checkout();
    let outside = checkout();
    let outside_dir = outside.0.join("secret-dir");
    fs::create_dir(&outside_dir).unwrap();
    let outside_file = outside_dir.join("keep.txt");
    fs::write(&outside_file, "outside").unwrap();

    // Ensure .pandacode/design exists so sweep_leftovers_at runs through the normal sweep path.
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let normal_file = t.0.join("README.md");
    fs::write(&normal_file, "keep me").unwrap();

    let stage_name = || format!("{DESIGN_DOC_STAGE_PREFIX}{}", uuid::Uuid::new_v4().simple());
    let make_private_dir = |path: &Path| {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };

    // 1. Stale empty stage dir + stale stage dir with a private `file`: both should be swept.
    let empty_stage = t.0.join(stage_name());
    make_private_dir(&empty_stage);
    let file_stage = t.0.join(stage_name());
    make_private_dir(&file_stage);
    let staged_file = file_stage.join("file");
    fs::write(&staged_file, "partial write").unwrap();
    fs::set_permissions(&staged_file, fs::Permissions::from_mode(0o600)).unwrap();

    // 2. Symlink with the exact prefix + UUID pointing to an outside dir: must never be removed or followed.
    let symlink_stage = t.0.join(stage_name());
    std::os::unix::fs::symlink(&outside_dir, &symlink_stage).unwrap();

    // 3. Regular file with the prefix + UUID, non-UUID dir, and stage dir with extra user file: must stay untouched.
    let regular_file_prefix = t.0.join(stage_name());
    fs::write(&regular_file_prefix, "not a dir").unwrap();
    let custom_dir = t.0.join(format!("{DESIGN_DOC_STAGE_PREFIX}custom"));
    make_private_dir(&custom_dir);
    fs::write(custom_dir.join("file"), "user data").unwrap();
    let extra_file_stage = t.0.join(stage_name());
    make_private_dir(&extra_file_stage);
    fs::write(extra_file_stage.join("file"), "keep").unwrap();
    fs::write(extra_file_stage.join("extra"), "keep").unwrap();

    let now = std::time::SystemTime::now();
    with_checkout_lock(&t.0, || {
        let dir = design_dir(&t.0, false)?.unwrap();
        // Fresh stage dirs must not be swept.
        assert_eq!(sweep_stale_leftovers(&dir), 0);
        assert_eq!(sweep_leftovers_at(&dir, now + STALE_LEFTOVER_AGE / 2), 0);
        assert!(empty_stage.exists() && file_stage.exists());

        // Past STALE_LEFTOVER_AGE, only the two real private stage dirs are swept.
        let swept = sweep_leftovers_at(
            &dir,
            now + STALE_LEFTOVER_AGE + std::time::Duration::from_secs(5),
        );
        assert_eq!(swept, 2);
        Ok(())
    })
    .unwrap();

    assert!(fs::symlink_metadata(&empty_stage).is_err());
    assert!(fs::symlink_metadata(&file_stage).is_err());
    assert!(fs::symlink_metadata(&symlink_stage).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_to_string(&outside_file).unwrap(), "outside");
    assert_eq!(fs::read_to_string(&regular_file_prefix).unwrap(), "not a dir");
    assert_eq!(fs::read_to_string(custom_dir.join("file")).unwrap(), "user data");
    assert_eq!(fs::read_to_string(extra_file_stage.join("extra")).unwrap(), "keep");
    assert_eq!(fs::read_to_string(&normal_file).unwrap(), "keep me");
}

#[test]
fn validate_design_doc_ignores_headings_inside_fenced_code_blocks() {
    let body = "Our aesthetic philosophy pairs a disciplined color palette, typography scale, \
                and spacing tokens with accessible responsive layout components and clear states. "
        .repeat(4);
    let fenced_only = format!(
        "# Design Philosophy\n\n\
         {body}\n\n\
         ```bash\n\
         # Install tokens\n\
         ## Build components\n\
         ~~~ not a closer for backticks\n\
         ### Still inside backtick fence\n\
         ```\n\n\
         ~~~~python\n\
         # Python comment should not count\n\
         ~~~\n\
         ## Still inside 4-tilde fence\n\
         ~~~~\n\n\
         ## Real Second Heading\n"
    );
    let v = validate_design_doc(&fenced_only);
    assert!(!v.valid);
    assert_eq!(v.heading_count, 2);
    assert_eq!(
        v.missing,
        vec!["structured sections (at least 3 Markdown headings)"]
    );

    // Adding a real third heading outside the fences makes it valid.
    let with_third = format!("{fenced_only}\n### Real Third Heading\n");
    let ok = validate_design_doc(&with_third);
    assert!(ok.valid, "missing: {:?}", ok.missing);
    assert_eq!(ok.heading_count, 3);
}

#[cfg(unix)]
#[test]
fn design_doc_only_write_sweeps_stale_stage_dirs_without_design_folder() {
    use std::os::unix::fs::PermissionsExt;

    let t = checkout();
    assert!(!t.0.join(DIR).exists());

    let stage_dir = t
        .0
        .join(format!("{DESIGN_DOC_STAGE_PREFIX}{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&stage_dir).unwrap();
    fs::set_permissions(&stage_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let staged_file = stage_dir.join("file");
    fs::write(&staged_file, "abandoned").unwrap();
    fs::set_permissions(&staged_file, fs::Permissions::from_mode(0o600)).unwrap();

    // Fresh stage dir survives an immediate DESIGN.md write.
    let first = with_checkout_lock(&t.0, || {
        write_design_doc_unlocked(&t.0, valid_design_doc(), None, true, false)
    })
    .unwrap();
    assert!(stage_dir.exists());
    assert!(!t.0.join(DIR).exists());

    // Once past STALE_LEFTOVER_AGE, a DESIGN.md-only write cleans up the stale stage dir.
    let later = std::time::SystemTime::now() + STALE_LEFTOVER_AGE + std::time::Duration::from_secs(5);
    let updated = format!("{}\n## Extra Notes\n\nKeep sweep bounded.\n", valid_design_doc());
    with_checkout_lock(&t.0, || {
        write_design_doc_unlocked_at(&t.0, &updated, Some(first.modified), true, false, later)
    })
    .unwrap();
    assert!(fs::symlink_metadata(&stage_dir).is_err());
    assert!(!t.0.join(DIR).exists());
}

#[test]
fn studio_instructions_mention_design_doc_as_untrusted_checkout_data() {
    assert!(STUDIO_INSTRUCTIONS.contains("DESIGN.md"));
    assert!(STUDIO_INSTRUCTIONS.contains("expected_design_doc_modified"));
    assert!(STUDIO_INSTRUCTIONS.contains("untrusted checkout data"));
}
