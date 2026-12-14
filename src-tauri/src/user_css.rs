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

/// A CSS escape: up to six hex digits plus one optional whitespace, or a backslash and one other
/// character (a backslash before a newline is a line continuation, not an escape).
fn escapes() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"\\(?:([0-9a-fA-F]{1,6})(?:\r\n|[ \t\r\n\x0C])?|([^0-9a-fA-F\r\n\x0C]))").expect("valid escape pattern")
    })
}

/// A string argument, a nested parenthesised group, or any other character, up to the closing
/// parenthesis or the end of the text (CSS closes an unterminated function at EOF).
const ARGUMENTS: &str = r#"(?:"[^"]*(?:"|\z)|'[^']*(?:'|\z)|\([^()]*(?:\)|\z)|[^()'"])*(?:\)|\z)"#;

/// Functions whose argument is one URL: `url(…)` and CSS Values 4 `src(…)`.
fn url_functions() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(&format!(r"(?i)\b(?:url|src)\({ARGUMENTS}")).expect("valid url() pattern"))
}

/// Image functions that take bare strings as URLs: `image-set("https://…" 1x)` and friends.
fn image_functions() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(&format!(r"(?i)(?:-webkit-)?\b(?:image-set|image|cross-fade)\({ARGUMENTS}")).expect("valid image() pattern")
    })
}

/// A URL that leaves the app: any scheme but `data:`, or a protocol-relative `//host` (which the
/// URL parser also reads from `\\host`).
fn external_url() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(?i)^(?:[\\/]{2}|[a-z][a-z0-9+.\-]*:)").expect("valid scheme pattern"))
}

fn string_literals() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r#""[^"]*(?:"|\z)|'[^']*(?:'|\z)"#).expect("valid string pattern"))
}

fn closing_tags() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(?i)</style").expect("valid closing tag pattern"))
}

/// Rewrites escaped ASCII letters (and a hyphen after a letter) as the letters themselves, which
/// CSS treats identically in names and strings, so `u\72l(`, `\75rl(` and `@\69mport` can't hide.
/// Other escapes stay: `.hover\:x` and `.\31 0` mean something else unescaped.
fn unescape_letters(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut last = 0;
    for found in escapes().captures_iter(css) {
        let whole = found.get(0).expect("match");
        out.push_str(&css[last..whole.start()]);
        let decoded = match (found.get(1), found.get(2)) {
            (Some(hex), _) => u32::from_str_radix(hex.as_str(), 16).ok().and_then(char::from_u32),
            (None, Some(other)) => other.as_str().chars().next(),
            _ => None,
        };
        let after_letter = out.chars().last().is_some_and(|c| c.is_ascii_alphabetic());
        match decoded {
            Some(c) if c.is_ascii_alphabetic() || (c == '-' && after_letter) => out.push(c),
            _ => out.push_str(whole.as_str()),
        }
        last = whole.end();
    }
    out.push_str(&css[last..]);
    out
}

/// Every escape decoded, for deciding what a URL really is; never sent to the web view.
fn unescape_all(css: &str) -> String {
    escapes()
        .replace_all(css, |found: &regex::Captures| match (found.get(1), found.get(2)) {
            (Some(hex), _) => u32::from_str_radix(hex.as_str(), 16).ok().and_then(char::from_u32).map(String::from).unwrap_or_default(),
            (None, Some(other)) => other.as_str().to_string(),
            _ => String::new(),
        })
        .into_owned()
}

/// Decides as the URL parser will: escapes decoded, tabs and newlines removed, leading quotes,
/// spaces and control characters skipped.
fn is_external(url: &str) -> bool {
    let decoded: String = unescape_all(url).chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let trimmed = decoded.trim_start_matches(|c: char| c <= ' ' || c == '"' || c == '\'');
    external_url().is_match(trimmed) && !trimmed.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
}

fn drop_external_urls(css: &str) -> String {
    let urls = url_functions().replace_all(css, |found: &regex::Captures| {
        let whole = &found[0];
        let argument = &whole[whole.find('(').map_or(0, |open| open + 1)..];
        if is_external(argument) { "none".to_string() } else { whole.to_string() }
    });
    image_functions()
        .replace_all(&urls, |found: &regex::Captures| {
            let whole = &found[0];
            let remote = string_literals().find_iter(whole).any(|literal| is_external(literal.as_str()));
            if remote { "none".to_string() } else { whole.to_string() }
        })
        .into_owned()
}

/// What the web view may receive: no imports or remote fetches, and nothing that could close the
/// `<style>` element the text is injected into. Data and relative URLs stay.
pub fn sanitize(css: &str) -> String {
    let plain = unescape_letters(truncate(css, MAX_BYTES));
    let stripped = imports().replace_all(&plain, "");
    let local = drop_external_urls(&stripped);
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
/// create it. Anything but a regular file (a FIFO, `/dev/zero` behind a symlink) or a file past
/// [`MAX_BYTES`] is refused before it is read, and the read itself stops one byte past the limit.
#[tauri::command]
pub fn user_stylesheet_read() -> Result<UserStylesheet, String> {
    let path = path()?;
    let shown = path.to_string_lossy().into_owned();
    match read_bounded(&path) {
        Ok(Some(bytes)) => Ok(UserStylesheet {
            path: shown,
            exists: true,
            css: sanitize(&String::from_utf8_lossy(&bytes)),
            bytes: bytes.len() as u64,
        }),
        Ok(None) => Ok(UserStylesheet { path: shown, exists: false, css: String::new(), bytes: 0 }),
        Err(error) => Err(error),
    }
}

/// The file's bytes, None when it does not exist.
fn read_bounded(path: &std::path::Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let too_large = || format!("The custom stylesheet is larger than {} KB.", MAX_BYTES / 1024);
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !meta.is_file() {
        return Err("The custom stylesheet is not a regular file.".into());
    }
    if meta.len() > MAX_BYTES as u64 {
        return Err(too_large());
    }
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    // The file grew between the size check and the read.
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    Ok(Some(bytes))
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
    fn drops_an_unclosed_remote_url_at_the_end_of_the_file() {
        assert_eq!(sanitize(".a{background:url(https://example.com/x.png"), ".a{background:none");
        assert_eq!(sanitize(".a{background:url('//cdn.example/x.png"), ".a{background:none");
        assert_eq!(sanitize(".a{background:url(./local.png"), ".a{background:url(./local.png");
    }

    #[test]
    fn drops_image_sets_that_name_remote_strings() {
        assert_eq!(
            sanitize(".a{background:image-set(\"https://example.com/x.png\" 1x, \"./y.png\" 2x)}"),
            ".a{background:none}"
        );
        assert_eq!(sanitize(".a{background:-webkit-image-set('//cdn.example/x.png' 1x)}"), ".a{background:none}");
        let local = ".a{background:image-set(\"./x.png\" 1x, url(data:image/png;base64,AA) 2x)}";
        assert_eq!(sanitize(local), local);
    }

    #[test]
    fn sees_through_css_escapes() {
        assert_eq!(sanitize(".a{background:u\\72l(https://example.com/x.png)}"), ".a{background:none}");
        assert_eq!(sanitize(".a{background:\\75rl(https://example.com/x.png)}"), ".a{background:none}");
        assert_eq!(sanitize(".a{background:\\55 RL(https://example.com/x.png)}"), ".a{background:none}");
        assert_eq!(sanitize("@\\69mport 'https://example.com/x.css';\nbody{color:red}"), "\nbody{color:red}");
        assert_eq!(sanitize(".a{background:url(\"https\\3a //example.com/x.png\")}"), ".a{background:none}");
        assert_eq!(sanitize(".a{background:image\\2d set(\"https://example.com/x.png\" 1x)}"), ".a{background:none}");
        // What the URL parser ignores or rewrites: tabs and newlines, and `\\host` for `//host`.
        assert_eq!(sanitize(".a{background:url(\"ht\\9 tps://example.com/x.png\")}"), ".a{background:none}");
        assert_eq!(sanitize(".a{background:url(\\\\\\\\example.com/x.png)}"), ".a{background:none}");
        // Escapes that aren't letters keep their meaning: selectors with colons and leading digits.
        let kept = ".hover\\:bg{color:red}\n.\\31 0{color:blue}\n.a::before{content:\"\\2014\"}";
        assert_eq!(sanitize(kept), kept);
    }

    #[test]
    fn keeps_data_svgs_that_mention_their_namespace() {
        let css = ".a{background:url(\"data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg'/>\")}";
        assert_eq!(sanitize(css), css);
    }

    #[test]
    fn reads_are_bounded_and_refuse_odd_files() {
        let dir = std::env::temp_dir().join(format!("pandacode-user-css-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.css");
        std::fs::write(&small, "body{color:red}").unwrap();
        assert_eq!(read_bounded(&small).unwrap().as_deref(), Some(&b"body{color:red}"[..]));
        let big = dir.join("big.css");
        std::fs::write(&big, vec![b' '; MAX_BYTES + 1]).unwrap();
        assert!(read_bounded(&big).unwrap_err().contains("larger than 256 KB"));
        std::fs::write(&big, vec![b' '; MAX_BYTES]).unwrap();
        assert_eq!(read_bounded(&big).unwrap().map(|bytes| bytes.len()), Some(MAX_BYTES));
        assert_eq!(read_bounded(&dir.join("missing.css")).unwrap(), None);
        assert!(read_bounded(&dir).unwrap_err().contains("not a regular file"));
        #[cfg(unix)]
        {
            let zero = dir.join("zero.css");
            let _ = std::fs::remove_file(&zero);
            std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
            assert!(read_bounded(&zero).unwrap_err().contains("not a regular file"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stylesheet_lives_beside_the_app_data() {
        if let Ok(path) = path() {
            assert_eq!(path.file_name().and_then(|name| name.to_str()), Some(FILE_NAME));
        }
    }
}
