//! The phone preview's hit map: the named elements of a rendered artboard (headings, links,
//! buttons, form fields, images with alt text and other labelled elements) with their
//! boxes, so the phone can say what a tap lands on ("Comment on “Start free” (link)"). Each
//! element also carries its selector-matching names (`id`, `classes`), so a pin anchored by
//! CSS id or class can be matched back to its element.
//!
//! It is read over CDP from the finished render, after the capture height is settled and
//! with the artboard's own scripts still disabled: one `Runtime.evaluate` in the trusted
//! capture shell walks the sandboxed artboard frame through prototype getters, so markup
//! cannot clobber the walk (`<input name="getAttribute">`). Everything it returns is
//! untrusted: [`parse_hit_map`] keeps only well-formed entries, cleans each label of hidden
//! characters, bounds it, clips each box to the captured image and caps the count at the
//! phone's own cap ([`MAX_PREVIEW_ELEMENTS`]).
use serde::Serialize;
use serde_json::Value;

/// The most elements a preview's hit map carries: the phone keeps no more
/// (`MAX_PREVIEW_ELEMENTS` in `mobile/src/connect/api/design.ts`).
pub(crate) const MAX_PREVIEW_ELEMENTS: usize = 2000;
/// The longest label sent, in characters; the phone quotes at most 40.
pub(crate) const MAX_LABEL_CHARS: usize = 120;
/// The longest `id` or class name sent, in characters: the phone keeps no more
/// (`MAX_SELECTOR_NAME` in `mobile/src/connect/api/design.ts`).
pub(crate) const MAX_SELECTOR_NAME: usize = 200;
/// The most class names one element sends (`MAX_CLASSES` in the phone's design API).
pub(crate) const MAX_ELEMENT_CLASSES: usize = 100;
/// The longest tag name kept (`blockquote` is 10).
const MAX_TAG: usize = 16;

/// An element's box in the preview's CSS pixels (the PNG's own pixels at scale 1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct HitBox {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

/// One named element of a rendered preview. `id` and `classes` are the element's
/// selector-matching names, additive for older phones: they are omitted when absent, and a
/// phone that predates them ignores them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct HitElement {
    pub(crate) tag: String,
    pub(crate) label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) classes: Vec<String>,
    pub(crate) bbox: HitBox,
}

/// Run in the capture shell after the render settles. Returns up to the cap of
/// `[tag, label, id, classes, x, y, width, height]` rows for visible, named elements of the
/// artboard frame, labels and names pre-trimmed to a bound (the host cleans them again).
/// Every DOM member is read through its prototype, never through the (clobberable) element
/// itself.
pub(super) fn hit_map_expression() -> String {
    format!(
        r#"(() => {{
    const get = (proto, prop) => Object.getOwnPropertyDescriptor(proto, prop).get;
    const frame = Document.prototype.getElementById.call(document, 'artboard');
    if (!frame) return [];
    const doc = get(HTMLIFrameElement.prototype, 'contentDocument').call(frame);
    if (!doc) return [];
    const query = Document.prototype.querySelectorAll;
    // Every `a`, not just `a[href]`: the offline sanitizer strips outside link targets.
    const list = query.call(doc, 'h1,h2,h3,h4,h5,h6,a,button,input,select,textarea,img[alt],[aria-label],[aria-labelledby],[role=button],[role=link],[role=heading],[role=img],label,[title]');
    const item = NodeList.prototype.item;
    const count = get(NodeList.prototype, 'length').call(list);
    const attr = Element.prototype.getAttribute;
    const closest = Element.prototype.closest;
    const tagName = get(Element.prototype, 'tagName');
    const rectOf = Element.prototype.getBoundingClientRect;
    const visible = Element.prototype.checkVisibility;
    const innerText = get(HTMLElement.prototype, 'innerText');
    const byId = Document.prototype.getElementById;
    // Cut by code points (never half a surrogate pair), after a cheap cut in code units.
    const bound = text => typeof text === 'string'
        ? Array.from(text.slice(0, {label_bound} * 4).replace(/\s+/g, ' ').trim()).slice(0, {label_bound}).join('')
        : '';
    const textOf = node => {{ try {{ return bound(innerText.call(node)); }} catch (_) {{ return ''; }} }};
    // Selector-matching names travel beside the label, so a pin anchored by CSS id or class
    // can be matched without parsing the label.
    const classesOf = node => {{
        const raw = attr.call(node, 'class');
        if (typeof raw !== 'string') return [];
        const names = [];
        for (const name of raw.split(/\s+/)) {{
            if (name) names.push(bound(name));
            if (names.length >= {class_cap}) break;
        }}
        return names;
    }};
    const labelOf = (node, tag) => {{
        const aria = bound(attr.call(node, 'aria-label'));
        if (aria) return aria;
        const ids = bound(attr.call(node, 'aria-labelledby'));
        if (ids) {{
            const parts = [];
            for (const id of ids.split(' ').slice(0, 8)) {{
                const target = byId.call(doc, id);
                if (target) parts.push(textOf(target));
            }}
            const joined = bound(parts.join(' '));
            if (joined) return joined;
        }}
        if (tag === 'img') return bound(attr.call(node, 'alt'));
        if (tag === 'input' || tag === 'textarea' || tag === 'select') {{
            const labels = get(HTMLInputElement.prototype, 'labels');
            try {{
                const found = tag === 'input' ? labels.call(node) : null;
                if (found && get(NodeList.prototype, 'length').call(found)) {{
                    const text = textOf(item.call(found, 0));
                    if (text) return text;
                }}
            }} catch (_) {{}}
            const hint = bound(attr.call(node, 'placeholder')) || bound(attr.call(node, 'title'));
            if (hint) return hint;
            if (tag === 'input') {{
                const type = bound(attr.call(node, 'type')).toLowerCase();
                if (type === 'submit' || type === 'button' || type === 'reset') return bound(attr.call(node, 'value'));
            }}
            return '';
        }}
        return textOf(node) || bound(attr.call(node, 'title'));
    }};
    const rows = [];
    for (let i = 0; i < Math.min(count, {scan}) && rows.length < {cap}; i++) {{
        try {{
            const node = item.call(list, i);
            if (closest.call(node, '[aria-hidden="true"],[hidden]')) continue;
            if (visible && !visible.call(node, {{ opacityProperty: true, visibilityProperty: true }})) continue;
            const rect = rectOf.call(node);
            if (!(rect.width >= 1 && rect.height >= 1)) continue;
            const tag = String(tagName.call(node)).toLowerCase();
            const label = labelOf(node, tag);
            if (!label) continue;
            rows.push([tag, label, bound(attr.call(node, 'id')), classesOf(node), rect.x, rect.y, rect.width, rect.height]);
        }} catch (_) {{}}
    }}
    return rows;
}})()"#,
        label_bound = MAX_LABEL_CHARS * 2,
        class_cap = MAX_ELEMENT_CLASSES,
        scan = MAX_PREVIEW_ELEMENTS * 10,
        cap = MAX_PREVIEW_ELEMENTS,
    )
}

/// The hit map from the raw rows the expression returned, for an image `width` × `height`
/// CSS pixels: malformed rows dropped, labels cleaned and bounded, boxes clipped to the
/// image (an element wholly outside it is dropped), at most [`MAX_PREVIEW_ELEMENTS`].
pub(crate) fn parse_hit_map(raw: &Value, width: u32, height: u32) -> Vec<HitElement> {
    let Some(rows) = raw.as_array() else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| hit_element(row, f64::from(width), f64::from(height)))
        .take(MAX_PREVIEW_ELEMENTS)
        .collect()
}

fn hit_element(row: &Value, width: f64, height: f64) -> Option<HitElement> {
    let row = row.as_array().filter(|row| row.len() == 8)?;
    let tag = row[0].as_str()?.trim().to_ascii_lowercase();
    if tag.is_empty() || tag.len() > MAX_TAG || !tag.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let label = clean_label(row[1].as_str()?);
    if label.is_empty() {
        return None;
    }
    let id = clean_selector_name(row[2].as_str().unwrap_or_default());
    let mut classes: Vec<String> = Vec::new();
    if let Some(names) = row[3].as_array() {
        for name in names.iter().filter_map(Value::as_str) {
            let name = clean_selector_name(name);
            if !name.is_empty() && !classes.contains(&name) {
                classes.push(name);
                if classes.len() == MAX_ELEMENT_CLASSES {
                    break;
                }
            }
        }
    }
    let number = |at: usize| row[at].as_f64().filter(|n| n.is_finite());
    let (x, y, w, h) = (number(4)?, number(5)?, number(6)?, number(7)?);
    let (left, top) = (x.max(0.0), y.max(0.0));
    let (right, bottom) = ((x + w).min(width), (y + h).min(height));
    if right - left < 1.0 || bottom - top < 1.0 {
        return None;
    }
    Some(HitElement {
        tag,
        label,
        id,
        classes,
        bbox: HitBox {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        },
    })
}

/// An `id` or class name from the walk, exactly as a selector must quote it: hidden
/// characters removed (the shared hidden-text rule) and cut to [`MAX_SELECTOR_NAME`]
/// characters. A name still holding whitespace afterwards is not a valid `id` or class
/// token, so it is dropped rather than sent as a selector that matches nothing (or a
/// different element).
fn clean_selector_name(raw: &str) -> String {
    let (visible, _) = super::super::strip_disallowed_invisible(raw, false);
    let visible = visible.trim();
    if visible.is_empty() || visible.chars().any(char::is_whitespace) {
        return String::new();
    }
    match visible.char_indices().nth(MAX_SELECTOR_NAME) {
        Some((end, _)) => visible[..end].to_owned(),
        None => visible.to_owned(),
    }
}

/// `label` with whitespace runs collapsed, hidden characters (the design hidden-text rule:
/// bidi controls, zero-width marks, tags, stray selectors, controls) removed, trimmed and
/// cut to [`MAX_LABEL_CHARS`] characters.
pub(crate) fn clean_label(label: &str) -> String {
    let collapsed = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let (visible, _) = super::super::strip_disallowed_invisible(&collapsed, false);
    let visible = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    match visible.char_indices().nth(MAX_LABEL_CHARS) {
        Some((end, _)) => visible[..end].trim_end().to_owned(),
        None => visible,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_become_clipped_cleaned_elements() {
        let raw = json!([
            ["H1", "  Start\n  free ", "hero", ["title", "large"], 10, 20, 300, 40],
            ["a", "Pricing", "", [], -5, 1790, 50, 30],
            ["img", "\u{202E}Hero\u{200B} image", "team-photo", ["shot"], 0, 0, 390, 200],
        ]);
        let map = parse_hit_map(&raw, 390, 1800);
        assert_eq!(map.len(), 3);
        assert_eq!(map[0].tag, "h1");
        assert_eq!(map[0].label, "Start free");
        assert_eq!(map[0].id, "hero");
        assert_eq!(map[0].classes, ["title", "large"]);
        assert_eq!(map[0].bbox, HitBox { x: 10.0, y: 20.0, width: 300.0, height: 40.0 });
        // Clipped to the captured image.
        assert_eq!(map[1].bbox, HitBox { x: 0.0, y: 1790.0, width: 45.0, height: 10.0 });
        // Hidden characters never reach the phone.
        assert_eq!(map[2].label, "Hero image");
        let wire = serde_json::to_value(&map[0]).unwrap();
        assert_eq!(
            wire,
            json!({"tag": "h1", "label": "Start free", "id": "hero", "classes": ["title", "large"],
                "bbox": {"x": 10.0, "y": 20.0, "width": 300.0, "height": 40.0}})
        );
        // An element with no selector names serializes exactly as before they existed.
        let wire = serde_json::to_value(&map[1]).unwrap();
        assert_eq!(
            wire,
            json!({"tag": "a", "label": "Pricing", "bbox": {"x": 0.0, "y": 1790.0, "width": 45.0, "height": 10.0}})
        );
    }

    #[test]
    fn selector_names_are_cleaned_bounded_and_deduplicated() {
        let raw = json!([
            ["a", "Start free", "start-free", ["btn", "btn", "primary"], 0, 0, 10, 10],
            ["a", "Hidden", "\u{202E}start\u{200B}-free", ["\u{2066}btn"], 0, 0, 10, 10],
            ["a", "Spaced", "not an id", ["ok", "not a class"], 0, 0, 10, 10],
            ["a", "Typed", 7, "not-a-list", 0, 0, 10, 10],
            ["a", "Long", "i".repeat(MAX_SELECTOR_NAME + 50), ["c".repeat(MAX_SELECTOR_NAME + 50)], 0, 0, 10, 10],
            ["a", "Many", "", (0..MAX_ELEMENT_CLASSES + 20).map(|i| format!("c{i}")).collect::<Vec<_>>(), 0, 0, 10, 10],
        ]);
        let map = parse_hit_map(&raw, 390, 1800);
        assert_eq!(map.len(), 6);
        assert_eq!(map[0].id, "start-free");
        assert_eq!(map[0].classes, ["btn", "primary"]);
        // Hidden characters are stripped from names, as from labels.
        assert_eq!(map[1].id, "start-free");
        assert_eq!(map[1].classes, ["btn"]);
        // A name with whitespace is not a usable selector token: dropped, not sent.
        assert_eq!(map[2].id, "");
        assert_eq!(map[2].classes, ["ok"]);
        // Wrong JSON types read as absent rather than dropping the element.
        assert_eq!((map[3].id.as_str(), map[3].classes.len()), ("", 0));
        assert_eq!(map[4].id.chars().count(), MAX_SELECTOR_NAME);
        assert_eq!(map[4].classes[0].chars().count(), MAX_SELECTOR_NAME);
        assert_eq!(map[5].classes.len(), MAX_ELEMENT_CLASSES);
    }

    #[test]
    fn malformed_hidden_or_offscreen_rows_are_dropped() {
        let raw = json!([
            ["", "No tag", "", [], 0, 0, 10, 10],
            ["a b", "Bad tag", "", [], 0, 0, 10, 10],
            ["button", "", "", [], 0, 0, 10, 10],
            ["button", "\u{200B}\u{2066}", "", [], 0, 0, 10, 10],
            ["button", "Below", "", [], 0, 2000, 10, 10],
            ["button", "Tiny", "", [], 0, 0, 0.5, 10],
            ["button", "Short row", "", [], 0, 0, 10],
            ["button", 7, "", [], 0, 0, 10, 10],
            ["button", "NaN", "", [], "x", 0, 10, 10],
            "not a row",
            ["button", "Kept", "", [], 0, 0, 10, 10],
        ]);
        let map = parse_hit_map(&raw, 390, 1800);
        assert_eq!(map.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["Kept"]);
        assert!(parse_hit_map(&json!({"rows": []}), 390, 1800).is_empty());
    }

    #[test]
    fn labels_and_counts_are_bounded() {
        let long = "word ".repeat(100);
        let label = clean_label(&long);
        assert!(label.chars().count() <= MAX_LABEL_CHARS);
        assert!(!label.ends_with(' '));
        let rows: Vec<Value> = (0..MAX_PREVIEW_ELEMENTS + 50)
            .map(|i| json!(["a", format!("Link {i}"), "", [], 0, 0, 10, 10]))
            .collect();
        assert_eq!(parse_hit_map(&json!(rows), 390, 1800).len(), MAX_PREVIEW_ELEMENTS);
    }

    #[test]
    #[ignore = "Requires an installed Chrome/Chromium"]
    fn a_live_render_names_visible_labelled_elements_only() {
        let html = r#"<meta name="artboard-height" content="600"><style>body{margin:0}
            .gone{display:none} .ghost{visibility:hidden} .clear{opacity:0}</style>
            <h1 style="margin:0;height:50px">Welcome&#x200B; home</h1>
            <a href="/start" style="display:block;height:30px">Start free</a>
            <button id="menu" class="icon main" aria-label="Open menu" style="height:30px">☰</button>
            <form><input name="getAttribute" placeholder="Email address"></form>
            <img alt="Team photo" width="100" height="80" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">
            <button class="gone">Hidden button</button>
            <button class="ghost">Ghost button</button>
            <button class="clear">Clear button</button>
            <div aria-hidden="true"><a href="/x">Decorative link</a></div>
            <h2 style="position:absolute;top:2000px">Below the capture</h2>
            <script>document.body.innerHTML = '<h1>Script ran</h1>'</script>"#;
        let (_, width, elements) =
            super::super::render_artboard_preview(html, "", Some("light"), Some(390)).unwrap();
        assert_eq!(width, 390);
        let labels: Vec<_> = elements.iter().map(|e| (e.tag.as_str(), e.label.as_str())).collect();
        assert_eq!(
            labels,
            [
                ("h1", "Welcome home"),
                ("a", "Start free"),
                ("button", "Open menu"),
                ("input", "Email address"),
                ("img", "Team photo"),
            ],
            "{elements:?}"
        );
        assert_eq!(elements[0].bbox, HitBox { x: 0.0, y: 0.0, width: 390.0, height: 50.0 });
        assert_eq!(elements[1].bbox.y, 50.0);
        // Selector-matching names ride beside the label.
        assert_eq!(elements[2].id, "menu");
        assert_eq!(elements[2].classes, ["icon", "main"]);
        assert!(elements[0].id.is_empty() && elements[0].classes.is_empty());
    }

    #[test]
    fn the_walk_reads_the_dom_through_prototypes_and_honours_the_caps() {
        let script = hit_map_expression();
        for guard in [
            "Element.prototype.getAttribute",
            "Element.prototype.getBoundingClientRect",
            "Element.prototype.checkVisibility",
            "get(HTMLElement.prototype, 'innerText')",
            "[aria-hidden=\"true\"],[hidden]",
            "attr.call(node, 'id')",
            "attr.call(node, 'class')",
        ] {
            assert!(script.contains(guard), "{guard}");
        }
        assert!(script.contains(&format!("rows.length < {MAX_PREVIEW_ELEMENTS}")));
        assert!(script.contains(&format!("names.length >= {MAX_ELEMENT_CLASSES}")));
        // Read-only: it never writes to the artboard or runs its code.
        for forbidden in ["innerHTML", "eval(", "Function(", ".click", "setAttribute"] {
            assert!(!script.contains(forbidden), "{forbidden}");
        }
    }
}
