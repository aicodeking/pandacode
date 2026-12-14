//! URL, attribute and character-reference policy: media budgets, safe preview URLs,
//! attribute rewrites and HTML character-reference decoding.
use super::*;

#[derive(Default)]
pub(super) struct MediaCost {
    pub(super) pixels: u32,
    pub(super) font_bytes: usize,
}

pub(super) fn data_url_cost(value: &str) -> Option<MediaCost> {
    if !value.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    // Every accepted MIME header, including the optional ICO spelling, fits here.
    let comma = value.as_bytes().iter().take(48).position(|&b| b == b',')?;
    let (header, payload) = (&value[..comma], &value[comma + 1..]);
    let header = header.to_ascii_lowercase();
    let mime = header.strip_prefix("data:")?.strip_suffix(";base64")?;
    let font = match mime {
        "font/ttf" | "font/otf" => true,
        "image/png"
        | "image/jpeg"
        | "image/jpg"
        | "image/gif"
        | "image/webp"
        | "image/avif"
        | "image/bmp"
        | "image/x-icon"
        | "image/vnd.microsoft.icon" => false,
        _ => return None,
    };
    let engine = if payload.ends_with('=') {
        &STANDARD
    } else {
        &STANDARD_NO_PAD
    };
    let bytes = engine.decode(payload).ok()?;
    if font {
        Some(MediaCost {
            font_bytes: raster::decoded_font_bytes(mime, &bytes)?,
            pixels: 0,
        })
    } else {
        Some(MediaCost {
            pixels: raster::raster_pixels(mime, &bytes)?,
            font_bytes: 0,
        })
    }
}

/// An in-page reference exactly as `previewUrl` in `src/design-tokens.ts` keeps it: `#`
/// followed only by `A-Z a-z 0-9 _ . : -` (a bare `#` included), nothing else: no
/// whitespace, newline, quote, paren or trailing CSS.
pub(in super::super) fn safe_fragment_url(value: &str) -> bool {
    value.strip_prefix('#').is_some_and(|id| {
        id.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
    })
}

/// A URL an artboard preview may keep: validated inline base64 images and fonts,
/// in-page `#` references ([`safe_fragment_url`]) only where `allow_fragment` (an `href`, or
/// a CSS `url()`, as in `src/design-tokens.ts`), and empty values. Anything else (http(s),
/// `//`, `file:`, other `data:` documents, absolute or relative paths, entity-encoded tricks,
/// a `#` in `src`, `poster`, `action` or `formaction`) is dropped.
pub(crate) fn safe_preview_url(raw: &str, allow_fragment: bool) -> bool {
    preview_url_cost(raw, allow_fragment).is_some()
}

pub(super) fn preview_url_cost(raw: &str, allow_fragment: bool) -> Option<MediaCost> {
    let value = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    if value.is_empty() || (allow_fragment && safe_fragment_url(value)) {
        Some(MediaCost::default())
    } else {
        data_url_cost(value)
    }
}

/// Whether a URL attribute may keep an in-page `#` reference: only `href` (its local name,
/// so `xlink:href` on SVG `<use>` too), as in `src/design-tokens.ts`.
pub(in super::super) fn fragment_attr(name: &str) -> bool {
    name.rsplit(':')
        .next()
        .is_some_and(|local| local.eq_ignore_ascii_case("href"))
}

/// One attribute as a preview keeps it, from its raw `name`, separator (`=` with any
/// whitespace) and value as written. Handlers (`on*`) are removed. `style` is decoded once,
/// as the browser would, filtered by [`sanitize_css`] and written back escaped, so quoted
/// font names survive while an encoded `url(` cannot. Inert values retain their character
/// references. URL attributes reject encoded URLs and keep only `data:` and `#`
/// values (`#` only on `href`; `srcset`, `imagesrcset`, `srcdoc`, `ping` and `xml:base`
/// never, as in `src/design-tokens.ts`).
/// A `<` inside a quoted value is escaped first: the same bytes read as raw text (inside
/// `<textarea>`, say) could otherwise open a real tag that this attribute's quotes hid from
/// the scan.
pub(super) fn sanitize_attr(
    tag: &str,
    raw_name: &str,
    separator: &str,
    raw_value: &str,
    viewport: Option<u32>,
) -> String {
    let name = raw_name.to_ascii_lowercase();
    let local = name.rsplit(':').next().unwrap_or(&name);
    // Like the Studio, judge handlers on the local name too (`xlink:onclick`).
    if name.starts_with("on") || local.starts_with("on") || autofocus_attr(&name) {
        return String::new();
    }
    // Reserved `data-pandacode-*` markers belong only to Studio's injected shells; on any
    // other start tag the attribute goes, not the element.
    if name.starts_with("data-pandacode-") || local.starts_with("data-pandacode-") {
        return String::new();
    }
    if matches!(name.as_str(), "id" | "name")
        && clobbering_attribute(tag, &name, quoted_value(raw_value).unwrap_or(raw_value))
    {
        return String::new();
    }
    if separator.is_empty() && URL_ATTRS.contains(&local) {
        return String::new();
    }
    let quoted = raw_value.starts_with(['"', '\'']);
    if local == "href"
        && quoted_value(raw_value)
            .unwrap_or(raw_value)
            .trim()
            .is_empty()
    {
        return String::new();
    }
    let value = if quoted {
        if raw_value.contains('<') {
            filter_url_attributes(raw_value, safe_preview_url).replace('<', "&lt;")
        } else {
            raw_value.to_owned()
        }
    } else {
        raw_value.to_owned()
    };
    if let Some(css) = css_attribute_value(tag, local, &value) {
        return style_attr(raw_name, separator, &preview_css(&css, viewport));
    }
    let never_kept =
        local.ends_with("srcset") || matches!(local, "srcdoc" | "ping") || name == "xml:base";
    let url_attr = URL_ATTRS.contains(&local) || URL_ATTRS.contains(&name.as_str());
    let unsafe_url = url_attr
        && (never_kept
            || CHAR_REF.is_match(&value)
            || value.contains('\\')
            || !safe_preview_url(&value, fragment_attr(&name)));
    // Preserve well-formed inert values. An unquoted raw '=' is invalid in HTML
    // and can hide a second attribute from other consumers of the markup.
    let ambiguous_unquoted = !quoted && value.contains('=') && CHAR_REF.is_match(&value);
    if never_kept || unsafe_url || ambiguous_unquoted {
        format!("{raw_name}{separator}\"\"")
    } else {
        format!("{raw_name}{separator}{value}")
    }
}

pub(super) fn autofocus_attr(name: &str) -> bool {
    name.rsplit(':')
        .next()
        .is_some_and(|local| local.eq_ignore_ascii_case("autofocus"))
}

/// Mirrors the Studio's static document and form member lists. Rust does not have DOM
/// prototypes to query. A name that retains an ampersand may hold an unsupported entity.
pub(super) fn clobbering_attribute(tag: &str, attribute: &str, value: &str) -> bool {
    const DOCUMENT_MEMBERS: &str = "querySelector querySelectorAll body head documentElement \
        createElement createRange createTreeWalker getElementById getElementsByTagName \
        getElementsByClassName getElementsByName styleSheets defaultView activeElement \
        adoptedStyleSheets location domain cookie write writeln open close forms images links \
        scripts all children firstElementChild lastElementChild fonts readyState contains \
        elementFromPoint elementsFromPoint ownerDocument nodeType constructor toString valueOf \
        hasOwnProperty __proto__";
    const FORM_MEMBERS: &str = "getAttribute hasAttribute closest style tagName localName \
        namespaceURI nodeName nodeType getBoundingClientRect getClientRects querySelector \
        querySelectorAll parentElement parentNode children childNodes firstChild classList \
        className dataset textContent innerHTML outerHTML id ownerDocument elements length submit \
        reset attributes matches contains focus blur click offsetWidth offsetHeight clientWidth \
        clientHeight clientLeft clientTop scrollWidth scrollHeight constructor toString valueOf \
        hasOwnProperty __proto__";
    let value = decode_char_refs(value);
    value.contains('&')
        || ((attribute == "name" || matches!(tag, "img" | "image" | "object"))
            && DOCUMENT_MEMBERS
                .split_ascii_whitespace()
                .any(|name| name == value))
        || (matches!(
            tag,
            "button"
                | "fieldset"
                | "input"
                | "object"
                | "output"
                | "select"
                | "textarea"
                | "img"
                | "image"
        ) && FORM_MEMBERS
            .split_ascii_whitespace()
            .any(|name| name == value))
}

/// The text between a value's matching outer quotes, or `None` when it is unquoted or its
/// quote never closes (an unterminated value runs to the end of the input).
pub(in super::super) fn quoted_value(raw: &str) -> Option<&str> {
    let quote = raw.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    (raw.len() >= 2 && raw.ends_with(quote)).then(|| &raw[1..raw.len() - 1])
}

/// A sanitized `style` attribute, quoted with whichever quote the CSS lacks (double when it
/// has neither or both) so `font-family: "Inter"` stays readable to the CSS filters that
/// run over the whole document. Every `&`, `<` and `>` is escaped, so the browser decodes
/// exactly `css` and a later pass decodes the same text again: the output is a fixed point.
pub(in super::super) fn style_attr(raw_name: &str, separator: &str, css: &str) -> String {
    let quote = if css.contains('"') && !css.contains('\'') {
        '\''
    } else {
        '"'
    };
    let mut value = css
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    if quote == '"' {
        value = value.replace('"', "&quot;");
    }
    format!("{raw_name}{separator}{quote}{value}{quote}")
}

/// Named references decoded in attribute values. `legacy` names are also recognised
/// without their `;`, as browsers do, unless an alphanumeric or `=` follows. Any other
/// name stays literal, and its `&` is escaped on output, so the browser shows it as text.
pub(in super::super) const NAMED_REFS: &[(&str, char, bool)] = &[
    ("amp", '&', true),
    ("AMP", '&', true),
    ("lt", '<', true),
    ("LT", '<', true),
    ("gt", '>', true),
    ("GT", '>', true),
    ("quot", '"', true),
    ("QUOT", '"', true),
    ("apos", '\'', false),
    ("nbsp", '\u{a0}', true),
];

/// Windows-1252 code points that numeric references in 0x80..=0x9F decode to.
pub(in super::super) const C1_REMAP: &[(u32, char)] = &[
    (0x80, '\u{20ac}'),
    (0x82, '\u{201a}'),
    (0x83, '\u{0192}'),
    (0x84, '\u{201e}'),
    (0x85, '\u{2026}'),
    (0x86, '\u{2020}'),
    (0x87, '\u{2021}'),
    (0x88, '\u{02c6}'),
    (0x89, '\u{2030}'),
    (0x8a, '\u{0160}'),
    (0x8b, '\u{2039}'),
    (0x8c, '\u{0152}'),
    (0x8e, '\u{017d}'),
    (0x91, '\u{2018}'),
    (0x92, '\u{2019}'),
    (0x93, '\u{201c}'),
    (0x94, '\u{201d}'),
    (0x95, '\u{2022}'),
    (0x96, '\u{2013}'),
    (0x97, '\u{2014}'),
    (0x98, '\u{02dc}'),
    (0x99, '\u{2122}'),
    (0x9a, '\u{0161}'),
    (0x9b, '\u{203a}'),
    (0x9c, '\u{0153}'),
    (0x9e, '\u{017e}'),
    (0x9f, '\u{0178}'),
];

/// Decodes character references once, the way an HTML parser decodes an attribute value:
/// decimal `&#NNN;` and hex `&#xHHH;` with or without `;` (zero, surrogates and values past
/// U+10FFFF become U+FFFD; 0x80..=0x9F map through Windows-1252) and the named references
/// in [`NAMED_REFS`]. A decoded `&` is never decoded again, so `&amp;#117;` stays `&#117;`.
pub(crate) fn decode_char_refs(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        match decode_char_ref(tail) {
            Some((decoded, consumed)) => {
                out.push(decoded);
                rest = &tail[consumed..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// One reference after its `&`: the character and how many bytes of `tail` it used.
pub(in super::super) fn decode_char_ref(tail: &str) -> Option<(char, usize)> {
    let bytes = tail.as_bytes();
    if bytes.first() == Some(&b'#') {
        let hex = matches!(bytes.get(1), Some(b'x' | b'X'));
        let start = if hex { 2 } else { 1 };
        let digits = bytes[start..]
            .iter()
            .take_while(|b| {
                if hex {
                    b.is_ascii_hexdigit()
                } else {
                    b.is_ascii_digit()
                }
            })
            .count();
        if digits == 0 {
            return None;
        }
        let end = start + digits;
        let code = u32::from_str_radix(&tail[start..end], if hex { 16 } else { 10 }).ok();
        let decoded = match code {
            Some(0) | None => '\u{fffd}',
            Some(code) => C1_REMAP
                .iter()
                .find(|(from, _)| *from == code)
                .map(|(_, to)| *to)
                .or_else(|| char::from_u32(code))
                .unwrap_or('\u{fffd}'),
        };
        return Some((decoded, end + usize::from(bytes.get(end) == Some(&b';'))));
    }
    NAMED_REFS.iter().find_map(|&(name, decoded, legacy)| {
        let after = tail.strip_prefix(name)?;
        if after.starts_with(';') {
            return Some((decoded, name.len() + 1));
        }
        let next = after.bytes().next();
        (legacy && !next.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'='))
            .then_some((decoded, name.len()))
    })
}
