fn is_hidden(ch: char) -> bool {
    matches!(ch,
        '\u{061C}' | '\u{200E}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200D}'
        | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{00AD}' | '\u{E0000}'..='\u{E007F}'
        | '\u{3164}' | '\u{115F}' | '\u{1160}' | '\u{FFA0}' | '\u{180E}' | '\u{034F}'
        | '\u{2028}' | '\u{2029}' | '\u{E0100}'..='\u{E01EF}'
    ) || (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r'))
}

pub(crate) fn first_hidden_unicode(s: &str) -> Option<char> {
    s.chars().find(|&ch| is_hidden(ch))
}

pub(crate) fn escape_hidden_unicode(s: &str) -> String {
    use std::fmt::Write;
    let mut escaped = String::with_capacity(s.len());
    for ch in s.chars() {
        if is_hidden(ch) {
            let _ = write!(escaped, "⟦U+{:04X}⟧", u32::from(ch));
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

pub(crate) fn reject_hidden_unicode(s: &str) -> crate::Result<()> {
    if let Some(ch) = first_hidden_unicode(s) {
        return Err(format!("Executable text contains hidden Unicode ⟦U+{:04X}⟧. Remove it before continuing.", u32::from(ch)));
    }
    Ok(())
}

/// Approval payloads are display-only. Preserve every field while making
/// hidden characters in rendered text visible.
pub(super) fn escape_preview_payload(value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::String(text) => *text = escape_hidden_unicode(text),
        Value::Array(items) => items.iter_mut().for_each(escape_preview_payload),
        Value::Object(fields) => fields.values_mut().for_each(escape_preview_payload),
        _ => {}
    }
}

#[test]
fn nested_approval_payloads_render_hidden_characters_visibly() {
    let mut payload = serde_json::json!({"action": "Review", "details": [{"description": "edit \u{202E}file"}]});
    escape_preview_payload(&mut payload);
    assert_eq!(payload["details"][0]["description"], "edit ⟦U+202E⟧file");
}

#[test]
fn hidden_characters_are_identified_and_rendered_visibly() {
    for ch in ['\u{061C}', '\u{200F}', '\u{202E}', '\u{2069}', '\u{200B}',
        '\u{2064}', '\u{FEFF}', '\u{00AD}', '\u{E007F}', '\0', '\u{009F}'] {
        assert_eq!(first_hidden_unicode(&format!("a{ch}b")), Some(ch));
        assert_eq!(escape_hidden_unicode(&format!("a{ch}b")), format!("a⟦U+{:04X}⟧b", u32::from(ch)));
    }
    assert_eq!(first_hidden_unicode("日本語 👋\t\n\r"), None);
}

#[test]
fn invisible_fillers_and_supplementary_selectors_are_rejected() {
    for ch in ['\u{3164}', '\u{115F}', '\u{1160}', '\u{FFA0}', '\u{180E}', '\u{034F}',
        '\u{2028}', '\u{2029}', '\u{E0100}', '\u{E0110}', '\u{E01EF}'] {
        assert_eq!(first_hidden_unicode(&ch.to_string()), Some(ch));
        assert!(reject_hidden_unicode(&ch.to_string()).is_err());
    }
    assert_eq!(first_hidden_unicode("☀\u{FE0F} \u{FE00}"), None);
}
