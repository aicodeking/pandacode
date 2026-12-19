use super::*;

fn svg_text(url: &str) -> String {
    let payload = url.strip_prefix("data:image/svg+xml;base64,").expect("an SVG data URL");
    String::from_utf8(base64::engine::general_purpose::STANDARD.decode(payload).unwrap()).unwrap()
}

fn folder() -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("pandacode-custom-icon-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

#[test]
fn one_emoji_is_accepted_and_text_or_several_are_refused() {
    for single in ["🐼", " 🚀 ", "👨\u{200D}👩\u{200D}👧", "🇩🇪", "👍🏽", "1\u{FE0F}\u{20E3}", "❤\u{FE0F}", "🏳\u{FE0F}\u{200D}🌈"] {
        assert_eq!(emoji(single).as_deref(), Ok(single.trim()), "{single:?}");
    }
    for refused in ["", "   ", "A", "ab", "🐼🐼", "🐼 🚀", "🐼a", "中", "🇩🇪🇫🇷", "\u{7}🐼", "<svg>"] {
        assert!(emoji(refused).is_err(), "{refused:?}");
    }
    assert!(emoji(&"🏳\u{FE0F}\u{200D}".repeat(8)).is_err(), "longer than the byte limit");
}

/// CJK, kana and Hangul are text, not emoji (#705): one such letter is refused, while the emoji
/// that share the old symbol range (arrows, dingbats, stars, the circled ideographs) still pass.
#[test]
fn script_letters_are_not_emoji() {
    for letter in ["あ", "ア", "ㄅ", "ㄱ", "한", "ｱ", "〇", "々", "「", "⺀", "⼀", "㈀", "Ⅻ", "ⓐ", "→"] {
        assert!(emoji(letter).is_err(), "{letter:?}");
    }
    for symbol in ["⭐", "☀\u{FE0F}", "✅", "⬆\u{FE0F}", "↩\u{FE0F}", "⌚", "▶\u{FE0F}", "㊗\u{FE0F}", "〽\u{FE0F}", "™\u{FE0F}", "#\u{FE0F}\u{20E3}"] {
        assert_eq!(emoji(symbol).as_deref(), Ok(symbol), "{symbol:?}");
    }
}

#[test]
fn colors_must_be_six_digit_hex_and_are_lowercased() {
    assert_eq!(color("#3E63DD").as_deref(), Ok("#3e63dd"));
    for refused in ["3e63dd", "#3e63d", "#3e63ddd", "#gggggg", "red", "#fff", "\"/><script>", ""] {
        assert!(color(refused).is_err(), "{refused:?}");
    }
}

#[test]
fn picked_images_pass_the_found_icon_checks_and_size_limit() {
    let root = folder();
    let png = root.join("mine.png");
    std::fs::write(&png, PNG).unwrap();
    let choice = Request::Image { path: Some(png.to_string_lossy().into()), data: None }.into_choice().unwrap();
    let encoded = base64::engine::general_purpose::STANDARD.encode(PNG);
    assert_eq!(choice, Choice::Image(format!("data:image/png;base64,{encoded}")));

    // The type comes from the bytes, not the name.
    let svg = root.join("logo.png");
    std::fs::write(&svg, "<?xml version='1.0'?><svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
    let Choice::Image(url) = Request::Image { path: Some(svg.to_string_lossy().into()), data: None }.into_choice().unwrap() else { panic!() };
    assert!(url.starts_with("data:image/svg+xml;base64,"));
    let ico = root.join("favicon.ico");
    std::fs::write(&ico, [0u8, 0, 1, 0, 1, 0]).unwrap();
    let Choice::Image(url) = Request::Image { path: Some(ico.to_string_lossy().into()), data: None }.into_choice().unwrap() else { panic!() };
    assert!(url.starts_with("data:image/x-icon;base64,"));

    let text = root.join("notes.png");
    std::fs::write(&text, "not an image").unwrap();
    assert!(Request::Image { path: Some(text.to_string_lossy().into()), data: None }.into_choice().is_err());
    let large = root.join("large.png");
    let mut bytes = PNG.to_vec();
    bytes.resize((LIMIT + 1) as usize, 0);
    std::fs::write(&large, &bytes).unwrap();
    assert_eq!(Request::Image { path: Some(large.to_string_lossy().into()), data: None }.into_choice(), Err("Choose an image up to 256 KB.".into()));
    bytes.truncate(LIMIT as usize);
    std::fs::write(&large, &bytes).unwrap();
    assert!(Request::Image { path: Some(large.to_string_lossy().into()), data: None }.into_choice().is_ok(), "exactly 256 KB");

    assert!(Request::Image { path: Some(root.to_string_lossy().into()), data: None }.into_choice().is_err(), "a folder");
    assert!(Request::Image { path: Some("relative.png".into()), data: None }.into_choice().is_err());
    assert!(Request::Image { path: None, data: None }.into_choice().is_err());
    assert!(Request::Image { path: Some(png.to_string_lossy().into()), data: Some(String::new()) }.into_choice().is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn browser_uploads_are_decoded_and_checked_the_same_way() {
    let encoded = base64::engine::general_purpose::STANDARD.encode(PNG);
    let choice = Request::Image { path: None, data: Some(format!("data:application/octet-stream;base64,{encoded}")) }.into_choice().unwrap();
    assert_eq!(choice, Choice::Image(format!("data:image/png;base64,{encoded}")), "stored with the sniffed type");
    let text = base64::engine::general_purpose::STANDARD.encode("hello");
    assert!(Request::Image { path: None, data: Some(format!("data:image/png;base64,{text}")) }.into_choice().is_err());
    assert!(Request::Image { path: None, data: Some("data:image/png,plain".into()) }.into_choice().is_err());
    assert!(Request::Image { path: None, data: Some("data:image/png;base64,***".into()) }.into_choice().is_err());
    let oversized = base64::engine::general_purpose::STANDARD.encode(vec![0u8; (LIMIT + 3) as usize]);
    assert!(Request::Image { path: None, data: Some(format!("data:image/png;base64,{oversized}")) }.into_choice().is_err());
}

#[test]
fn stored_values_round_trip_and_invalid_ones_read_as_automatic() {
    let encoded = base64::engine::general_purpose::STANDARD.encode(PNG);
    for choice in [
        Choice::Emoji("🐼".into()),
        Choice::Color("#30a46c".into()),
        Choice::Image(format!("data:image/png;base64,{encoded}")),
    ] {
        assert_eq!(Choice::decode(&choice.encode()), Some(choice));
    }
    for invalid in ["", "emoji:", "emoji:ab", "color:#FFF", "color:#30A46C", "image:data:image/svg+xml;base64,AAAA",
        &format!("image:data:image/svg+xml;base64,{encoded}"), "other:🐼", "🐼"] {
        assert_eq!(Choice::decode(invalid), None, "{invalid:?}");
    }
}

#[test]
fn emoji_and_color_render_as_escaped_svg_tiles() {
    let emoji = svg_text(&Choice::Emoji("🐼".into()).data_url("ignored"));
    assert!(emoji.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\"") && emoji.contains(">🐼</text>"));

    let tile = svg_text(&Choice::Color("#3e63dd".into()).data_url("  workbench"));
    assert!(tile.contains("fill=\"#3e63dd\"") && tile.contains(">W</text>") && tile.contains("fill=\"#ffffff\""), "{tile}");
    let light = svg_text(&Choice::Color("#ffc53d".into()).data_url("app"));
    assert!(light.contains("fill=\"#141414\"") && light.contains(">A</text>"), "dark ink on a light tile");

    // A name is markup-escaped, and an empty name still draws a tile.
    assert!(svg_text(&Choice::Color("#000000".into()).data_url("<b>")).contains(">&lt;</text>"));
    assert!(svg_text(&Choice::Color("#000000".into()).data_url("&co")).contains(">&amp;</text>"));
    assert!(svg_text(&Choice::Color("#000000".into()).data_url("\"q")).contains(">&quot;</text>"));
    assert!(svg_text(&Choice::Color("#000000".into()).data_url("   ")).contains(">·</text>"));
    assert!(svg_text(&Choice::Color("#000000".into()).data_url("ßeta")).contains(">S</text>"));
}

#[test]
fn a_chosen_icon_wins_over_the_one_found_in_the_folder() {
    let root = folder();
    std::fs::write(root.join("favicon.png"), PNG).unwrap();
    let found = resolve(None, "app", &root).unwrap();
    assert!(found.starts_with("data:image/png;base64,"));
    let emoji = Choice::Emoji("🐼".into());
    assert_eq!(resolve(Some(&emoji), "app", &root), Some(emoji.data_url("app")));
    let empty = folder();
    assert_eq!(resolve(None, "app", &empty), None);
    assert!(resolve(Some(&Choice::Color("#30a46c".into())), "app", &empty).is_some(), "no folder icon needed");
    assert_eq!(summary(None), Summary { kind: "auto", value: None });
    assert_eq!(summary(Some(&emoji)), Summary { kind: "emoji", value: Some("🐼".into()) });
    assert_eq!(summary(Some(&Choice::Image("data:".into()))).value, None, "image bytes never travel in a summary");
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(empty).unwrap();
}

#[test]
fn requests_deserialize_from_the_ipc_shape() {
    let request: Request = serde_json::from_value(serde_json::json!({"kind": "color", "value": "#30A46C"})).unwrap();
    assert_eq!(request.into_choice(), Ok(Choice::Color("#30a46c".into())));
    let request: Request = serde_json::from_value(serde_json::json!({"kind": "emoji", "value": "🐼"})).unwrap();
    assert_eq!(request.into_choice(), Ok(Choice::Emoji("🐼".into())));
    assert!(serde_json::from_value::<Request>(serde_json::json!({"kind": "auto"})).is_err());
}
