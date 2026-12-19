//! The icon a user chose for a project (`set_project_icon`): an image they picked, one emoji, or
//! the initial-letter tile on a color. It is stored with the project (`projects.custom_icon`,
//! see `storage/project_icons.rs`) as one tagged string and resolved here, so the desktop
//! sidebar and paired phones (`projects.icons`) show the same `data:` URL. Emoji and color
//! become a small SVG generated here; a picked image passes the same checks as a found icon
//! and is stored as a copy, so its original file is never read again.
use std::io::Read;
use std::path::Path;

use base64::Engine;
use serde::{Deserialize, Serialize};

use super::{sniff, LIMIT};

type Result<T> = std::result::Result<T, String>;

/// The longest emoji accepted, in UTF-8 bytes (family and flag sequences fit easily).
pub const MAX_EMOJI_BYTES: usize = 32;

/// A project's chosen icon. Values are always validated (see [`Request::into_choice`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// A `data:image/png|svg+xml|x-icon;base64,…` URL of at most 256 KB of image bytes.
    Image(String),
    /// One emoji.
    Emoji(String),
    /// A `#rrggbb` color (lowercase) for the initial-letter tile.
    Color(String),
}

/// What `set_project_icon` receives as `icon` (null resets to Automatic).
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Request {
    /// A picked file: `path` from the native file dialog, or `data` (a `data:` URL) read by a
    /// browser file input. Exactly one is given.
    Image { path: Option<String>, data: Option<String> },
    Emoji { value: String },
    Color { value: String },
}

/// What `project_icon_choice` returns: the kind (`auto`, `image`, `emoji` or `color`) and, for
/// emoji and color, the value. Image bytes never travel with it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl Request {
    /// Validates the request and reads a picked file once.
    pub fn into_choice(self) -> Result<Choice> {
        match self {
            Request::Image { path: Some(path), data: None } => image(&read_picked(Path::new(&path))?),
            Request::Image { path: None, data: Some(data) } => image(&decode_data_url(&data)?),
            Request::Image { .. } => Err("Choose one image file.".into()),
            Request::Emoji { value } => emoji(&value).map(Choice::Emoji),
            Request::Color { value } => color(&value).map(Choice::Color),
        }
    }
}

impl Choice {
    /// The stored form: `image:<data url>`, `emoji:<emoji>` or `color:#rrggbb`.
    pub fn encode(&self) -> String {
        match self {
            Choice::Image(url) => format!("image:{url}"),
            Choice::Emoji(value) => format!("emoji:{value}"),
            Choice::Color(value) => format!("color:{value}"),
        }
    }

    /// Reads a stored value back, validating it again; anything else reads as Automatic.
    pub fn decode(stored: &str) -> Option<Choice> {
        let (kind, value) = stored.split_once(':')?;
        match kind {
            "image" => {
                let bytes = decode_data_url(value).ok()?;
                let media = sniff(&bytes)?;
                value.starts_with(&format!("data:{media};base64,")).then(|| Choice::Image(value.to_owned()))
            }
            "emoji" => emoji(value).ok().filter(|valid| valid == value).map(Choice::Emoji),
            "color" => color(value).ok().filter(|valid| valid == value).map(Choice::Color),
            _ => None,
        }
    }

    pub fn summary(&self) -> Summary {
        match self {
            Choice::Image(_) => Summary { kind: "image", value: None },
            Choice::Emoji(value) => Summary { kind: "emoji", value: Some(value.clone()) },
            Choice::Color(value) => Summary { kind: "color", value: Some(value.clone()) },
        }
    }

    /// The icon as a `data:` URL; `title` (the project's shown name) gives the tile's letter.
    pub fn data_url(&self, title: &str) -> String {
        match self {
            Choice::Image(url) => url.clone(),
            Choice::Emoji(value) => svg_url(&format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 32 32\"><text x=\"16\" y=\"17\" text-anchor=\"middle\" dominant-baseline=\"central\" font-size=\"27\">{}</text></svg>",
                escape(value)
            )),
            Choice::Color(value) => svg_url(&format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 32 32\"><rect width=\"32\" height=\"32\" rx=\"7\" fill=\"{value}\"/><text x=\"16\" y=\"16.5\" text-anchor=\"middle\" dominant-baseline=\"central\" font-family=\"-apple-system,BlinkMacSystemFont,'Segoe UI',system-ui,sans-serif\" font-size=\"18\" font-weight=\"600\" fill=\"{}\">{}</text></svg>",
                ink(value),
                escape(&initial(title))
            )),
        }
    }
}

/// The summary for a project with `choice`, Automatic when it has none.
pub fn summary(choice: Option<&Choice>) -> Summary {
    choice.map_or(Summary { kind: "auto", value: None }, Choice::summary)
}

/// The icon a project shows: its chosen one, else the one `find` detects in its folder.
pub fn resolve(choice: Option<&Choice>, title: &str, root: &Path) -> Option<String> {
    match choice {
        Some(choice) => Some(choice.data_url(title)),
        None => super::find(root),
    }
}

fn image(bytes: &[u8]) -> Result<Choice> {
    if bytes.len() as u64 > LIMIT {
        return Err("Choose an image up to 256 KB.".into());
    }
    let media = sniff(bytes).ok_or("Choose a PNG, SVG or ICO image.")?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(Choice::Image(format!("data:{media};base64,{encoded}")))
}

/// Reads a picked file once: a regular file of at most 256 KB (a FIFO never blocks the read).
fn read_picked(path: &Path) -> Result<Vec<u8>> {
    if !path.is_absolute() {
        return Err("Choose an image file.".into());
    }
    let checked = std::fs::metadata(path).map_err(|e| format!("Cannot open the image: {e}"))?;
    if !checked.is_file() {
        return Err("Choose an image file.".into());
    }
    let file = open_nonblocking(path).map_err(|e| format!("Cannot open the image: {e}"))?;
    let meta = file.metadata().map_err(|e| format!("Cannot open the image: {e}"))?;
    if !meta.is_file() {
        return Err("Choose an image file.".into());
    }
    if meta.len() > LIMIT {
        return Err("Choose an image up to 256 KB.".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|e| format!("Cannot read the image: {e}"))?;
    Ok(bytes)
}

fn open_nonblocking(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::File::open(path)
    }
}

/// The bytes of a base64 `data:` URL, refusing more than 256 KB before decoding.
fn decode_data_url(url: &str) -> Result<Vec<u8>> {
    let invalid = || "Choose a PNG, SVG or ICO image.".to_string();
    let (header, payload) = url.split_once(',').ok_or_else(invalid)?;
    if !header.starts_with("data:") || !header.ends_with(";base64") {
        return Err(invalid());
    }
    if payload.len() as u64 > LIMIT.div_ceil(3) * 4 {
        return Err("Choose an image up to 256 KB.".into());
    }
    base64::engine::general_purpose::STANDARD.decode(payload).map_err(|_| invalid())
}

/// One emoji, trimmed: no letters or text, no spaces or control characters, one glyph.
fn emoji(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("Type or paste one emoji.".into());
    }
    let single = value.len() <= MAX_EMOJI_BYTES
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        && value.chars().any(pictographic)
        && glyphs(value) == 1;
    if !single {
        return Err("Choose a single emoji.".into());
    }
    Ok(value.to_owned())
}

/// Characters that only appear in emoji (and a few emoji-presentation symbols): the symbol and
/// pictograph blocks, never the CJK, kana, Hangul or other script letters between them.
fn pictographic(c: char) -> bool {
    matches!(
        c,
        '\u{00A9}' | '\u{00AE}' | '\u{203C}' | '\u{2049}' | '\u{20E3}' | '\u{2122}' | '\u{2139}'
            | '\u{2194}'..='\u{21AA}' | '\u{231A}'..='\u{23FF}' | '\u{24C2}' | '\u{25A0}'..='\u{27BF}'
            | '\u{2934}'..='\u{2935}' | '\u{2B00}'..='\u{2BFF}' | '\u{3030}' | '\u{303D}' | '\u{3297}' | '\u{3299}'
            | '\u{1F000}'..='\u{1FAFF}'
    )
}

/// Visible glyphs, counting a joined, modified or flag sequence once.
fn glyphs(value: &str) -> usize {
    let (mut count, mut joined, mut flag_open) = (0, false, false);
    for c in value.chars() {
        match c {
            '\u{200D}' => {
                joined = true;
                continue;
            }
            // Variation selectors, skin tones, tag characters and the keycap mark modify the glyph before.
            '\u{FE00}'..='\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}' | '\u{20E3}' => continue,
            // Two regional indicators make one flag.
            '\u{1F1E6}'..='\u{1F1FF}' if flag_open => {
                flag_open = false;
                continue;
            }
            '\u{1F1E6}'..='\u{1F1FF}' => flag_open = true,
            _ => flag_open = false,
        }
        if std::mem::take(&mut joined) {
            continue;
        }
        count += 1;
    }
    count
}

/// A `#rrggbb` color, lowercased.
fn color(value: &str) -> Result<String> {
    let value = value.trim();
    let valid = value.len() == 7 && value.starts_with('#') && value[1..].chars().all(|c| c.is_ascii_hexdigit());
    if !valid {
        return Err("Choose a color as #rrggbb.".into());
    }
    Ok(value.to_ascii_lowercase())
}

/// White or near-black letter ink, whichever contrasts more with the tile.
fn ink(color: &str) -> &'static str {
    let channel = |at: usize| {
        let value = f64::from(u8::from_str_radix(&color[at..at + 2], 16).unwrap_or(0)) / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    let luminance = 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
    // Contrast with white is 1.05 / (L + .05); with near-black (L ≈ .006) it is (L + .05) / .056.
    if 1.05 / (luminance + 0.05) >= (luminance + 0.05) / 0.056 { "#ffffff" } else { "#141414" }
}

/// The tile's letter: the name's first character, uppercased, or a dot for an empty name.
fn initial(title: &str) -> String {
    title
        .trim()
        .chars()
        .next()
        .filter(|c| !c.is_control())
        .and_then(|c| c.to_uppercase().next())
        .map_or_else(|| "·".to_owned(), String::from)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn svg_url(svg: &str) -> String {
    format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg))
}

#[cfg(test)]
mod tests;
