//! Settings → Appearance → Custom stylesheet: one local CSS file applied after the app's own styles.
//!
//! Nothing here runs a script or reaches the network. The file is read from the app data directory,
//! stripped of `@import` and remote `url()` values, and truncated so a huge file cannot stall a paint.

use regex::Regex;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::OnceLock;

/// The file the user edits, beside the app's other data.
pub const FILE_NAME: &str = "user.css";
/// A stylesheet past this size is cut; a user stylesheet is a handful of rules, not a theme bundle.
pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserStylesheet {
    pub path: String,
    pub exists: bool,
    pub css: String,
    pub bytes: u64,
}

fn imports() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(?is)@import[^;{}]*;?").expect("valid @import pattern"))
}

fn remote_urls() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)url\(\s*['"]?\s*(?:https?:|//)[^)]*\)"#).expect("valid url() pattern")
    })
}

fn closing_tags() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(?i)</style").expect("valid closing tag pattern"))
}

/// What the web view may receive: no imports or remote fetches, and nothing that could close the
/// `<style>` element the text is injected into. Data and relative URLs stay.
pub fn sanitize(css: &str) -> String {
    let stripped = imports().replace_all(css, "");
    let local = remote_urls().replace_all(&stripped, "none");
    let escaped = closing_tags().replace_all(&local, "<\\/style");
    truncate(&escaped, MAX_BYTES).to_string()
}

fn truncate(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub fn path() -> Result<PathBuf, String> {
    crate::crash_guard::app_data_dir()
        .map(|dir| dir.join(FILE_NAME))
        .ok_or_else(|| "Could not find the app data directory.".to_string())
}

/// Reads and sanitizes the user stylesheet. A missing file is not an error: Settings says where to
/// create it.
#[tauri::command]
pub fn user_stylesheet_read() -> Result<UserStylesheet, String> {
    let path = path()?;
    let shown = path.to_string_lossy().into_owned();
    match std::fs::read(&path) {
        Ok(bytes) => Ok(UserStylesheet {
            path: shown,
            exists: true,
            css: sanitize(&String::from_utf8_lossy(&bytes)),
            bytes: bytes.len() as u64,
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(UserStylesheet {
            path: shown,
            exists: false,
            css: String::new(),
            bytes: 0,
        }),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_ordinary_rules_and_custom_properties() {
        let css = ":root{--pane-tint:#101418}\n.panel{background:var(--pane-tint);font-size:13px}";
        assert_eq!(sanitize(css), css);
    }

    #[test]
    fn drops_import_rules_and_keeps_the_rules_after_them() {
        let css = "@import url(\"https://fonts.example/x.css\");\n@IMPORT 'other.css' screen;\nbody{letter-spacing:0.1px}";
        assert_eq!(sanitize(css), "\n\nbody{letter-spacing:0.1px}");
    }

    #[test]
    fn drops_remote_urls_but_keeps_data_and_relative_ones() {
        let css = ".a{background:url(https://example.com/x.png)}\n.b{background:url('//cdn.example/x.png')}\n.c{background:url(./local.png)}\n.d{background:url(data:image/png;base64,AAAA)}";
        assert_eq!(
            sanitize(css),
            ".a{background:none}\n.b{background:none}\n.c{background:url(./local.png)}\n.d{background:url(data:image/png;base64,AAAA)}"
        );
    }

    #[test]
    fn escapes_closing_style_tags_in_any_case() {
        assert_eq!(sanitize(".a{content:\"</style>\"}"), ".a{content:\"<\\/style>\"}");
        assert_eq!(sanitize(".a{content:\"</STYLE>\"}"), ".a{content:\"<\\/style>\"}");
    }

    #[test]
    fn cuts_at_the_size_limit_on_a_character_boundary() {
        let css = "é".repeat(MAX_BYTES);
        let cut = sanitize(&css);
        assert_eq!(cut.len(), MAX_BYTES);
        assert_eq!(cut.chars().count(), MAX_BYTES / 2);
    }

    #[test]
    fn stylesheet_lives_beside_the_app_data() {
        if let Ok(path) = path() {
            assert_eq!(path.file_name().and_then(|name| name.to_str()), Some(FILE_NAME));
        }
    }
}
