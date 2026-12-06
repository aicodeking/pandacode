//! Design tokens, compiled `tokens.css` and the `system.md` constitution.
use crate::checkout::checkout_token;
use super::read_lock::with_design_read_lock;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use super::{has_disallowed_invisible, strip_disallowed_invisible, Result};
use super::comments::open_snapshot;
use super::extract::extraction_key;
use super::file_io::{checked_read_metadata, oversized_read, read_stable_bytes};
use super::fs::{
    design_dir_for_write, file_fingerprint, fnv1a, js_revision, open_design_dir_read,
    sweep_stale_leftovers, DesignDir, WriteError,
};
#[cfg(test)]
use crate::checkout::with_checkout_lock;
#[cfg(test)]
use super::fs::design_dir;
use std::fs;

mod store;
pub use store::system_read;
#[cfg(test)]
pub use store::system_save;
pub(super) use store::{
    apply_design_doc, system_modified_in, system_read_in, system_read_unlocked, system_save_in,
    system_save_partial_unlocked, system_save_repair_unlocked, write_system_file,
    SYSTEM_UNVERIFIED_CONFLICT,
};
#[cfg(test)]
pub(super) use store::{
    save_design_text, system_modified, system_save_checked, system_save_checked_with_repair,
    system_save_with_writer, MAX_SYSTEM_SNAPSHOT, RULES_DAMAGED_REFUSAL, RULES_HIDDEN,
    SYSTEM_FILES, TOKENS_DAMAGED_REFUSAL,
};
#[cfg(all(test, unix))]
pub(super) use store::{read_system_file, system_revision};

// ---- Design system and canvas storage ----
pub(super) const MAX_SYSTEM: u64 = 256 * 1024;
pub(super) const MAX_TOKENS_PER_GROUP: usize = 256;
pub(super) const DEFAULT_RULES: &str = "# Design constitution\n\nUse semantic color tokens and the shared type, spacing, radius and shadow scales.\nKeep hierarchy clear, content realistic, and light/dark text contrast at least 4.5:1.\nReview foundations.html before creating screens. Inline styles and data assets only.\n";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DesignTokens {
    pub name: String,
    pub version: u32,
    pub fonts: BTreeMap<String, String>,
    pub colors: TokenColors,
    pub type_scale: BTreeMap<String, String>,
    pub space: BTreeMap<String, String>,
    pub radius: BTreeMap<String, String>,
    pub shadow: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TokenColors {
    pub light: BTreeMap<String, String>,
    pub dark: BTreeMap<String, String>,
}

pub(super) fn map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect()
}
impl Default for DesignTokens {
    fn default() -> Self {
        Self {
            name: "Studio foundations".into(),
            version: 1,
            fonts: map(&[
                ("display", "Georgia, serif"),
                ("body", "system-ui, sans-serif"),
                ("mono", "ui-monospace, monospace"),
            ]),
            colors: TokenColors {
                light: map(&[
                    ("bg", "#faf9f6"),
                    ("surface", "#ffffff"),
                    ("surfaceRaised", "#f2f1ec"),
                    ("text", "#202420"),
                    ("textMuted", "#5b625b"),
                    ("accent", "#24634d"),
                    ("onAccent", "#ffffff"),
                    ("border", "#dedfd8"),
                    ("success", "#237345"),
                    ("warning", "#805c12"),
                    ("danger", "#b03535"),
                ]),
                dark: map(&[
                    ("bg", "#171c19"),
                    ("surface", "#222a25"),
                    ("surfaceRaised", "#2d3831"),
                    ("text", "#f2f3ed"),
                    ("textMuted", "#b1bdb3"),
                    ("accent", "#a5d8bb"),
                    ("onAccent", "#17281f"),
                    ("border", "#3c4940"),
                    ("success", "#86d6a1"),
                    ("warning", "#edc878"),
                    ("danger", "#f29b9b"),
                ]),
            },
            type_scale: map(&[
                ("xs", "12px"),
                ("sm", "14px"),
                ("base", "16px"),
                ("md", "18px"),
                ("lg", "24px"),
                ("xl", "48px"),
                ("2xl", "72px"),
            ]),
            space: (1..=10)
                .map(|i| (i.to_string(), format!("{}px", i * 4)))
                .collect(),
            radius: map(&[
                ("sm", "6px"),
                ("md", "12px"),
                ("lg", "20px"),
                ("full", "999px"),
            ]),
            shadow: map(&[
                ("card", "0 2px 12px rgb(0 0 0 / 0.06)"),
                ("raised", "0 8px 28px rgb(0 0 0 / 0.12)"),
            ]),
            extra: BTreeMap::new(),
        }
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignSystemPayload {
    #[serde(default)]
    pub modified: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unverified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_id: Option<String>,
    pub has_system: bool,
    pub tokens: DesignTokens,
    pub tokens_css: String,
    pub rules: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_design_doc: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_doc: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub design_doc_modified: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub design_doc_valid: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub design_doc_unverified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_doc_warning: Option<String>,
}

/// The one fixed `compile_tokens` error a damaged `tokens.json` warning may repeat.
const SYSTEM_TOO_LARGE: &str = "Compiled design system is too large.";

/// Stable kebab-case names while preserving the usual --space-4 scale notation.
pub(crate) fn token_key(key: &str) -> String {
    let chars: Vec<_> = key.trim_start_matches('-').chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let previous_lower =
                i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit());
            let acronym_end = i > 0
                && chars[i - 1].is_ascii_uppercase()
                && chars.get(i + 1).is_some_and(char::is_ascii_lowercase);
            if (previous_lower || acronym_end) && !out.ends_with('-') {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c);
        } else if matches!(c, '_' | '.' | ' ') {
            out.push('-');
        }
    }
    out
}

pub(super) fn css_value_is_balanced(value: &str) -> bool {
    let mut quote = None;
    let mut escaped = false;
    let mut stack = Vec::new();
    for ch in value.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            ')' | ']' if stack.pop() != Some(ch) => return false,
            _ => {}
        }
    }
    !escaped && quote.is_none() && stack.is_empty()
}

/// Whether a token value may be compiled into `tokens.css`: bounded, free of declaration
/// and markup delimiters, loaders and comments, balanced, and free of hidden characters
/// ([`has_disallowed_invisible`]: zero-width, bidi, tag, variation selector and control
/// characters), as token names are.
pub(super) fn safe_css_value(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    !value.is_empty()
        && value.len() <= 2048
        && !has_disallowed_invisible(value, false)
        && !value
            .chars()
            .any(|c| matches!(c, ';' | '{' | '}' | '<' | '>' | '\\') || c.is_control())
        && ![
            "url(",
            "image-set(",
            "-webkit-image-set(",
            "image(",
            "element(",
            "src(",
            "cross-fade(",
            "@import",
            "expression(",
            "/*",
            "*/",
        ]
        .iter()
        .any(|s| lower.contains(s))
        && css_value_is_balanced(value)
}

pub(super) fn root_token_groups(tokens: &DesignTokens) -> [(&str, &BTreeMap<String, String>); 5] {
    [
        ("font-", &tokens.fonts),
        ("text-", &tokens.type_scale),
        ("space-", &tokens.space),
        ("radius-", &tokens.radius),
        ("shadow-", &tokens.shadow),
    ]
}

pub(super) fn built_in_owns_extra(tokens: &DesignTokens, key: &str) -> bool {
    let (key, dark) = match key.strip_prefix("dark.") {
        Some(key) => (key, true),
        None => (key, false),
    };
    let owns = |prefix: &str, group: &BTreeMap<String, String>| {
        key.strip_prefix(prefix)
            .is_some_and(|name| group.keys().any(|candidate| token_key(candidate) == name))
    };
    if dark {
        owns("color-", &tokens.colors.dark)
    } else {
        root_token_groups(tokens)
            .into_iter()
            .chain([("color-", &tokens.colors.light)])
            .any(|(prefix, group)| owns(prefix, group))
    }
}

pub(super) fn valid_extra_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub(super) fn check_tokens(tokens: &DesignTokens) -> Result<()> {
    if tokens.name.trim().is_empty()
        || tokens.name.len() > 200
        || has_disallowed_invisible(&tokens.name, false)
        || tokens.version == 0
    {
        return Err("Design tokens need a name and positive version.".into());
    }
    if !["display", "body", "mono"]
        .iter()
        .all(|k| tokens.fonts.contains_key(*k))
    {
        return Err("Fonts must define display, body and mono.".into());
    }
    for (group, has_dark_aliases) in [
        (&tokens.fonts, false),
        (&tokens.colors.light, false),
        (&tokens.colors.dark, false),
        (&tokens.type_scale, false),
        (&tokens.space, false),
        (&tokens.radius, false),
        (&tokens.shadow, false),
        (&tokens.extra, true),
    ] {
        if group.len() > MAX_TOKENS_PER_GROUP {
            return Err("A token category holds at most 256 entries.".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for (key, value) in group {
            let valid = !has_disallowed_invisible(key, false)
                && if has_dark_aliases {
                    valid_extra_name(key.strip_prefix("dark.").unwrap_or(key))
                } else {
                    extraction_key(key).is_some_and(|name| seen.insert(name))
                };
            if !valid {
                return Err("Token names must be unique CSS identifiers.".into());
            }
            if !safe_css_value(value) {
                return Err(format!("Unsafe CSS value for token {key}."));
            }
        }
    }
    if let Some(key) = tokens
        .extra
        .keys()
        .find(|key| built_in_owns_extra(tokens, key))
    {
        return Err(format!(
            "Extra token {key} duplicates a built-in CSS property."
        ));
    }
    let pretty_len = serde_json::to_string_pretty(tokens)
        .map_err(|e| e.to_string())?
        .len()
        + 1;
    if pretty_len as u64 > MAX_SYSTEM {
        return Err(SYSTEM_TOO_LARGE.into());
    }
    Ok(())
}

pub fn compile_tokens(tokens: &DesignTokens) -> Result<String> {
    check_tokens(tokens)?;
    let mut css = String::from(":root {\n");
    let mut declarations = |prefix: &str, group: &BTreeMap<String, String>| {
        for (k, v) in group {
            css.push_str(&format!("  --{prefix}{}: {v};\n", token_key(k)));
        }
    };
    for (prefix, group) in root_token_groups(tokens) {
        declarations(prefix, group);
    }
    for (k, v) in &tokens.extra {
        if !k.starts_with("dark.") {
            css.push_str(&format!("  --{k}: {v};\n"));
        }
    }
    for (k, v) in &tokens.colors.light {
        css.push_str(&format!("  --color-{}: {v};\n", token_key(k)));
    }
    css.push_str("}\n");
    for (theme, group) in [
        ("light", &tokens.colors.light),
        ("dark", &tokens.colors.dark),
    ] {
        css.push_str(&format!("[data-theme=\"{theme}\"] {{\n"));
        for (k, v) in group {
            css.push_str(&format!("  --color-{}: {v};\n", token_key(k)));
        }
        if theme == "dark" {
            // `extra` stays a string map; the dark. namespace stores source overrides.
            for (k, v) in &tokens.extra {
                if let Some(original) = k.strip_prefix("dark.") {
                    css.push_str(&format!("  --{original}: {v};\n"));
                }
            }
        }
        css.push_str("}\n");
    }
    if css.len() as u64 > MAX_SYSTEM {
        return Err(SYSTEM_TOO_LARGE.into());
    }
    Ok(css)
}
