//! The `act` batch: parsing and validation of each action, and key combos. Pure.
use serde::Deserialize;
use serde_json::Value;

mod keys;
mod menu;
pub use keys::*;
pub use menu::*;

pub const MAX_ACTIONS: usize = 20;
pub const MAX_TEXT: usize = 4000;
/// The longest `wait`; the call's deadline or a stop still ends it sooner.
pub const MAX_WAIT_MS: u64 = 30_000;
/// The longest `hold`; a stop releases the key at once.
pub const MAX_HOLD_MS: u64 = 5000;
pub const MAX_MENU_DEPTH: usize = 6;
/// The most points a `drag` path holds.
pub const MAX_PATH: usize = 32;
const MAX_MENU_TITLE: usize = 100;
/// Window points beyond this are a mistake, not a big display.
const MAX_COORD: f64 = 20_000.0;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
    /// The side buttons (other-mouse buttons 3 and 4).
    Back,
    Forward,
}

/// A place: an element ref, or window points.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Click {
        #[serde(rename = "ref")]
        reference: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        #[serde(default)]
        button: Button,
        count: Option<u8>,
        /// Held while clicking, e.g. ["cmd","shift"]: the click is then a synthetic event.
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Type {
        text: String,
        #[serde(rename = "ref")]
        reference: Option<String>,
    },
    Key {
        keys: String,
    },
    Scroll {
        #[serde(rename = "ref")]
        reference: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        #[serde(default)]
        dx: f64,
        #[serde(default)]
        dy: f64,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Hover {
        #[serde(rename = "ref")]
        reference: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
    },
    /// From `from` to `to`, or along `path` (window points, 2 to `MAX_PATH`).
    Drag {
        from: Option<Target>,
        to: Option<Target>,
        path: Option<Vec<[f64; 2]>>,
        #[serde(default)]
        button: Button,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Paste {
        text: String,
        #[serde(rename = "ref")]
        reference: Option<String>,
    },
    SetValue {
        #[serde(rename = "ref")]
        reference: String,
        text: String,
    },
    /// By UTF-16 range (start, len), or by `text` (its `occurrence`-th match, from 1).
    SelectText {
        #[serde(rename = "ref")]
        reference: String,
        start: Option<usize>,
        len: Option<usize>,
        text: Option<String>,
        occurrence: Option<usize>,
    },
    Focus {
        #[serde(rename = "ref")]
        reference: String,
    },
    Perform {
        #[serde(rename = "ref")]
        reference: String,
        name: String,
    },
    Wait {
        ms: u64,
    },
    /// A menu bar item by titles, e.g. ["File", "New"].
    Menu {
        path: Vec<String>,
    },
    /// A key or chord held down for `ms`, then released (a stop releases it at once). A bare
    /// modifier ("shift") is pressed, `ms` waited, and kept down for the rest of the batch:
    /// later clicks, keys, scrolls and drags carry it. It is released when the batch ends.
    Hold {
        key: String,
        ms: u64,
    },
    /// A button pressed and left down until its `mouse_up` (a long press, a custom drag).
    /// Each is paired in the batch; one left down by a failure or stop is released.
    MouseDown {
        #[serde(rename = "ref")]
        reference: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        #[serde(default)]
        button: Button,
    },
    MouseUp {
        #[serde(rename = "ref")]
        reference: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        #[serde(default)]
        button: Button,
    },
}

impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Click { .. } => "click",
            Action::Type { .. } => "type",
            Action::Key { .. } => "key",
            Action::Scroll { .. } => "scroll",
            Action::Hover { .. } => "hover",
            Action::Drag { .. } => "drag",
            Action::Paste { .. } => "paste",
            Action::SetValue { .. } => "set_value",
            Action::SelectText { .. } => "select_text",
            Action::Focus { .. } => "focus",
            Action::Perform { .. } => "perform",
            Action::Wait { .. } => "wait",
            Action::Menu { .. } => "menu",
            Action::Hold { .. } => "hold",
            Action::MouseDown { .. } => "mouse_down",
            Action::MouseUp { .. } => "mouse_up",
        }
    }
}

fn place(reference: &Option<String>, x: Option<f64>, y: Option<f64>) -> Result<(), String> {
    match (reference, x, y) {
        (Some(r), None, None) => crate::computer::tree::parse_ref(r).map(|_| ()).ok_or_else(|| format!("bad ref {r:?}")),
        (None, Some(x), Some(y)) if x.is_finite() && y.is_finite() && x.abs() <= MAX_COORD && y.abs() <= MAX_COORD => Ok(()),
        (None, Some(_), Some(_)) => Err("x/y out of range".into()),
        _ => Err("give ref, or x and y".into()),
    }
}
fn text(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_TEXT || text.contains('\0') {
        return Err(format!("text is over {MAX_TEXT} characters or holds NUL"));
    }
    Ok(())
}
fn reference(r: &str) -> Result<(), String> {
    crate::computer::tree::parse_ref(r).map(|_| ()).ok_or_else(|| format!("bad ref {r:?}"))
}

fn check(action: &Action) -> Result<(), String> {
    match action {
        Action::Click { reference, x, y, count, modifiers, .. } => {
            place(reference, *x, *y)?;
            if count.is_some_and(|c| !(1..=3).contains(&c)) {
                return Err("count is 1 to 3".into());
            }
            modifier_flags(modifiers).map(|_| ())
        }
        Action::Type { text: t, reference: r } | Action::Paste { text: t, reference: r } => {
            text(t)?;
            r.as_deref().map_or(Ok(()), reference)
        }
        Action::Key { keys } => valid_combo(keys),
        Action::Scroll { reference, x, y, dx, dy, modifiers } => {
            place(reference, *x, *y)?;
            if !(dx.is_finite() && dy.is_finite()) || dx.abs() > 100.0 || dy.abs() > 100.0 || (*dx == 0.0 && *dy == 0.0) {
                return Err("dx/dy are lines, -100 to 100, not both 0".into());
            }
            modifier_flags(modifiers).map(|_| ())
        }
        Action::Hover { reference, x, y } => place(reference, *x, *y),
        Action::Drag { modifiers, .. } => drag_points(action).map(|_| ()).and(modifier_flags(modifiers).map(|_| ())),
        Action::SetValue { reference: r, text: t } => reference(r).and(text(t)),
        Action::SelectText { reference: r, start, len, text: wanted, occurrence } => {
            reference(r)?;
            match (start, len, wanted) {
                (Some(start), Some(len), None) if *start <= 10_000_000 && *len <= 10_000_000 && occurrence.is_none() => Ok(()),
                (Some(_), Some(_), None) if occurrence.is_none() => Err("start/len out of range".into()),
                (None, None, Some(t)) if !t.is_empty() && occurrence.is_none_or(|n| (1..=10_000).contains(&n)) => text(t),
                _ => Err("give start and len, or text (and occurrence, from 1)".into()),
            }
        }
        Action::Focus { reference: r } => reference(r),
        Action::Perform { reference: r, name } => {
            reference(r)?;
            let valid = name.len() <= 48 && name.starts_with("AX") && name.len() > 2 && name.chars().all(|c| c.is_ascii_alphanumeric());
            if !valid {
                return Err("name is an AX action like AXPress or AXShowMenu".into());
            }
            if name == "AXRaise" {
                return Err("AXRaise brings the window to the front, which background use avoids; use pandacode_computer_app activate if the user wants it in front".into());
            }
            Ok(())
        }
        Action::Wait { ms } => {
            if *ms > MAX_WAIT_MS {
                return Err(format!("wait is at most {MAX_WAIT_MS} ms"));
            }
            Ok(())
        }
        Action::Menu { path } => {
            if path.is_empty() || path.len() > MAX_MENU_DEPTH {
                return Err(format!("path holds 1 to {MAX_MENU_DEPTH} menu titles"));
            }
            if path.iter().any(|t| t.trim().is_empty() || t.chars().count() > MAX_MENU_TITLE || t.contains('\0')) {
                return Err(format!("menu titles are 1 to {MAX_MENU_TITLE} characters"));
            }
            if path.iter().any(|t| services_title(t)) {
                return Err("the Services menu runs other apps' actions; it is not available".into());
            }
            Ok(())
        }
        Action::Hold { key, ms } => {
            if bare_modifier(key).is_none() {
                valid_combo(key)?;
            }
            if *ms > MAX_HOLD_MS {
                return Err(format!("hold is at most {MAX_HOLD_MS} ms"));
            }
            Ok(())
        }
        Action::MouseDown { reference, x, y, .. } | Action::MouseUp { reference, x, y, .. } => place(reference, *x, *y),
    }
}

/// A drag's points: `from` and `to`, or its `path` (2 to `MAX_PATH` window points).
pub fn drag_points(action: &Action) -> Result<Vec<Target>, String> {
    let Action::Drag { from, to, path, .. } = action else { return Err("not a drag".into()) };
    let points = match (from, to, path) {
        (Some(from), Some(to), None) => vec![from.clone(), to.clone()],
        (None, None, Some(path)) if (2..=MAX_PATH).contains(&path.len()) => path.iter().map(|[x, y]| Target { reference: None, x: Some(*x), y: Some(*y) }).collect(),
        (None, None, Some(_)) => return Err(format!("path holds 2 to {MAX_PATH} [x,y] points")),
        _ => return Err("give from and to, or path".into()),
    };
    points.iter().try_for_each(|p| place(&p.reference, p.x, p.y))?;
    Ok(points)
}

/// Every `mouse_down` is followed by a `mouse_up` of its button, with no second press of a
/// held button and no release of one that is not held.
fn paired(actions: &[Action]) -> Result<(), String> {
    let mut down: Vec<(usize, Button)> = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        match action {
            Action::MouseDown { button, .. } if down.iter().any(|(_, held)| held == button) => return Err(format!("Action {index} (mouse_down): {button:?} is already down; mouse_up first")),
            Action::MouseDown { button, .. } => down.push((index, *button)),
            // A click or drag of a held button would end the hold early at an unchecked point.
            Action::Click { button, .. } | Action::Drag { button, .. } if down.iter().any(|(_, held)| held == button) => return Err(format!("Action {index} ({}): {button:?} is held by a mouse_down; mouse_up first", action.kind())),
            Action::MouseUp { button, .. } => match down.iter().position(|(_, held)| held == button) {
                Some(at) => {
                    down.remove(at);
                }
                None => return Err(format!("Action {index} (mouse_up): no mouse_down of {button:?} before it")),
            },
            _ => {}
        }
    }
    match down.first() {
        Some((index, button)) => Err(format!("Action {index} (mouse_down): no mouse_up of {button:?} after it")),
        None => Ok(()),
    }
}


/// Whether an element with this role and subrole is a password field.
pub fn secure_field(role: &str, subrole: &str) -> bool {
    role == "AXSecureTextField" || subrole == "AXSecureTextField"
}

/// Whether key chord (`flags`, `code`) may be sent while a password field has focus: only
/// keys that leave the field (Tab, Shift+Tab, Escape), so no character, paste or Return
/// reaches it.
pub fn secure_key_allowed(flags: u64, code: u16) -> bool {
    const TAB: u16 = 48;
    const ESCAPE: u16 = 53;
    let bits = flags & (COMMAND | SHIFT | OPTION | CONTROL);
    matches!((bits, code), (0, TAB) | (SHIFT, TAB) | (0, ESCAPE))
}

/// The refusal for a key chord while a password field has focus.
pub fn secure_key_refusal(keys: &str) -> String {
    format!("The focused field is a password field: {keys} is not sent there (only tab, shift+tab and escape, which leave it). Ask the user to enter it with pandacode_computer_handoff.")
}

/// The refusal for text aimed at a password field (`what` names it).
pub fn secure_refusal(what: &str) -> String {
    format!("{what} is a password field: computer use never types, pastes or sets text there. Ask the user to enter it with pandacode_computer_handoff.")
}

/// The refusal when the focused element cannot be read before text or a paste is sent.
pub const UNCONFIRMED_FOCUS: &str = "couldn't confirm the focused field isn't a password field, so nothing was sent. Click or focus the field by ref first, or try again.";

/// What the text checks need to know about a focused element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Field {
    pub secure: bool,
    /// A multi-line text area: Return adds a line there and does not move focus.
    pub multiline: bool,
}

/// A field from its role, subrole and whether it has `AXInsertionPointLineNumber`. A single
/// line field (or combo box) has a line number too, but Return there can submit and move focus.
pub fn field_of(role: &str, subrole: &str, has_line_number: bool) -> Field {
    let secure = secure_field(role, subrole);
    let multiline = !secure && (role == "AXTextArea" || (has_line_number && !matches!(role, "AXTextField" | "AXComboBox")));
    Field { secure, multiline }
}

/// The next piece of typed text and the rest: a piece ends after a Tab, or after a Return
/// outside a multi-line text area (either can move focus to another field), so focus is
/// checked again before the rest.
pub fn next_piece(text: &str, multiline: bool) -> (&str, &str) {
    let end = text.find(|c| c == '\t' || (!multiline && matches!(c, '\n' | '\r'))).map_or(text.len(), |at| at + 1);
    text.split_at(end)
}

/// Whether `text` goes into the focused field as one AXSelectedText insert: in a multi-line
/// text area anything (a Tab or Return is a character there, and an insert never moves
/// focus); elsewhere only text without Tab or Return, which go as keys (they move focus or
/// submit).
pub fn inserts_whole(text: &str, multiline: bool) -> bool {
    multiline || !text.contains(['\t', '\n', '\r'])
}

/// Whether key chord (`flags`, `code`) puts text into the focused field: a character key
/// without Command or Control, or a paste.
pub fn enters_text(flags: u64, code: u16) -> bool {
    pastes(flags, code) || (flags & (COMMAND | CONTROL) == 0 && key_char(code, flags).is_some_and(|c| !c.is_control()))
}

/// The batch, validated as a whole before anything runs. Errors name the action index.
pub fn parse(actions: &Value) -> Result<Vec<Action>, String> {
    let items = actions.as_array().ok_or("actions must be an array")?;
    if items.is_empty() || items.len() > MAX_ACTIONS {
        return Err(format!("actions holds 1 to {MAX_ACTIONS} actions"));
    }
    let actions = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let action: Action = serde_json::from_value(item.clone()).map_err(|e| format!("Action {index}: {e}"))?;
            check(&action).map_err(|e| format!("Action {index} ({}): {e}", action.kind()))?;
            Ok(action)
        })
        .collect::<Result<Vec<_>, String>>()?;
    paired(&actions)?;
    Ok(actions)
}

/// Whole scroll lines: rounded, but never 0 for a nonzero request (0.3 scrolls one line).
pub fn scroll_lines(lines: f64) -> i32 {
    let rounded = lines.round();
    (if rounded == 0.0 && lines != 0.0 { lines.signum() } else { rounded }) as i32
}

/// Text in pieces of at most `max` UTF-16 units, never splitting a character (an emoji's
/// surrogate pair stays together).
pub fn utf16_chunks(text: &str, max: usize) -> Vec<Vec<u16>> {
    let mut chunks: Vec<Vec<u16>> = Vec::new();
    let mut buffer = [0u16; 2];
    for c in text.chars() {
        let units = c.encode_utf16(&mut buffer);
        match chunks.last_mut() {
            Some(last) if last.len() + units.len() <= max.max(2) => last.extend_from_slice(units),
            _ => chunks.push(units.to_vec()),
        }
    }
    chunks
}

/// The UTF-16 range (location, length) of the `occurrence`-th (from 1) match of `needle` in
/// `haystack`, which is what AXSelectedTextRange takes.
pub fn utf16_range_of(haystack: &str, needle: &str, occurrence: usize) -> Option<(usize, usize)> {
    let (at, _) = haystack.match_indices(needle).nth(occurrence.checked_sub(1)?)?;
    Some((haystack[..at].encode_utf16().count(), needle.encode_utf16().count()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_a_valid_batch() {
        let batch = parse(&json!([
            {"type":"click","ref":"e3"},
            {"type":"click","x":10,"y":20.5,"button":"right","count":2},
            {"type":"type","text":"hello","ref":"e4"},
            {"type":"key","keys":"cmd+shift+s"},
            {"type":"scroll","ref":"e5","dy":-3},
            {"type":"drag","from":{"ref":"e1"},"to":{"x":5,"y":6}},
            {"type":"paste","text":"x"},
            {"type":"set_value","ref":"e2","text":"v"},
            {"type":"select_text","ref":"e2","start":0,"len":3},
            {"type":"focus","ref":"e2"},
            {"type":"perform","ref":"e2","name":"AXShowMenu"},
            {"type":"wait","ms":200},
            {"type":"hover","ref":"e6"},
            {"type":"hover","x":3,"y":4},
            {"type":"menu","path":["File","Save As…"]}
        ]))
        .unwrap();
        assert_eq!(batch.len(), 15);
        assert_eq!(batch[14], Action::Menu { path: vec!["File".into(), "Save As…".into()] });
        assert_eq!(batch[13], Action::Hover { reference: None, x: Some(3.0), y: Some(4.0) });
        assert_eq!(batch[1], Action::Click { reference: None, x: Some(10.0), y: Some(20.5), button: Button::Right, count: Some(2), modifiers: Vec::new() });
    }

    #[test]
    fn back_and_forward_buttons_and_long_waits_parse() {
        let batch = parse(&json!([
            {"type":"click","x":1,"y":2,"button":"back"},
            {"type":"mouse_down","ref":"e2","button":"forward"},
            {"type":"mouse_up","ref":"e2","button":"forward"},
            {"type":"wait","ms":30_000}
        ]))
        .unwrap();
        assert_eq!(batch[0], Action::Click { reference: None, x: Some(1.0), y: Some(2.0), button: Button::Back, count: None, modifiers: Vec::new() });
        assert_eq!(batch[1], Action::MouseDown { reference: Some("e2".into()), x: None, y: None, button: Button::Forward });
        assert_eq!(batch[3], Action::Wait { ms: MAX_WAIT_MS });
    }

    #[test]
    fn rejects_bad_actions_with_their_index() {
        let bad = [
            (json!([]), "1 to 20"),
            (json!([{"type":"teleport","x":1,"y":1}]), "Action 0"),
            (json!([{"type":"hover"}]), "ref, or x and y"),
            (json!([{"type":"hover","ref":"e1","x":1,"y":1}]), "ref, or x and y"),
            (json!([{"type":"click"}]), "ref, or x and y"),
            (json!([{"type":"click","ref":"e1","x":1,"y":2}]), "ref, or x and y"),
            (json!([{"type":"click","x":1}]), "ref, or x and y"),
            (json!([{"type":"click","ref":"bogus"}]), "bad ref"),
            (json!([{"type":"click","x":1,"y":1,"count":9}]), "count"),
            (json!([{"type":"click","x":1,"y":1,"extra":true}]), "unknown field"),
            (json!([{"type":"wait","ms":10},{"type":"wait","ms":30_001}]), "Action 1 (wait): wait is at most 30000 ms"),
            (json!([{"type":"click","x":1,"y":1,"button":"side"}]), "unknown variant"),
            (json!([{"type":"click","ref":"e1","modifiers":["hyper"]}]), "modifier"),
            (json!([{"type":"select_text","ref":"e1","start":1}]), "start and len, or text"),
            (json!([{"type":"select_text","ref":"e1","start":1,"len":2,"text":"x"}]), "start and len, or text"),
            (json!([{"type":"select_text","ref":"e1","text":""}]), "start and len, or text"),
            (json!([{"type":"select_text","ref":"e1","text":"x","occurrence":0}]), "start and len, or text"),
            (json!([{"type":"key","keys":"hyper+s"}]), "modifier"),
            (json!([{"type":"key","keys":"cmd+"}]), "combo"),
            (json!([{"type":"perform","ref":"e1","name":"rm -rf"}]), "AX action"),
            (json!([{"type":"perform","ref":"e1","name":"AXRaise"}]), "AXRaise brings the window to the front"),
            (json!([{"type":"scroll","x":1,"y":1}]), "dx/dy"),
            (json!([{"type":"type","text":"a\u{0}b"}]), "NUL"),
            (json!([{"type":"click","x":1e9,"y":1}]), "range"),
        ];
        for (batch, want) in bad {
            let error = parse(&batch).unwrap_err();
            assert!(error.contains(want), "{batch} → {error}");
        }
        let many: Vec<_> = (0..21).map(|_| json!({"type":"wait","ms":1})).collect();
        assert!(parse(&json!(many)).is_err());
        assert!(parse(&json!([{"type":"type","text":"x".repeat(MAX_TEXT + 1)}])).is_err());
    }

    #[test]
    fn menu_paths_are_validated_and_matched_loosely() {
        for (batch, want) in [
            (json!([{"type":"menu","path":[]}]), "1 to 6"),
            (json!([{"type":"menu","path":["a","b","c","d","e","f","g"]}]), "1 to 6"),
            (json!([{"type":"menu","path":["File"," "]}]), "1 to 100"),
            (json!([{"type":"menu","path":["File","x".repeat(101)]}]), "1 to 100"),
            (json!([{"type":"menu","path":"File"}]), "Action 0"),
            (json!([{"type":"menu","path":["TextEdit","services"]}]), "Services"),
            (json!([{"type":"menu"}]), "path"),
        ] {
            let error = parse(&batch).unwrap_err();
            assert!(error.contains(want), "{batch} → {error}");
        }
        assert!(parse(&json!([{"type":"menu","path":["Format","Font","Bold"]}])).is_ok());
        assert!(menu_title_matches("Save As…", "save as"));
        assert!(menu_title_matches("Save As...", "Save As…"));
        assert!(menu_title_matches("Rename “draft.txt”…", "rename \"draft.txt\"..."));
        assert!(menu_title_matches(" File ", "FILE"));
        assert!(!menu_title_matches("New Window", "New"));
        assert!(!menu_title_matches("", ""), "an untitled item (a separator) never matches");
    }


    #[test]
    fn modifier_clicks_and_select_by_text() {
        let batch = parse(&json!([{"type":"click","ref":"e2","modifiers":["cmd","Shift"]},{"type":"select_text","ref":"e3","text":"needle","occurrence":2},{"type":"wait","ms":5000}])).unwrap();
        let Action::Click { modifiers, .. } = &batch[0] else { panic!() };
        assert_eq!(modifier_flags(modifiers), Ok(COMMAND | SHIFT));
        assert_eq!(batch[1], Action::SelectText { reference: "e3".into(), start: None, len: None, text: Some("needle".into()), occurrence: Some(2) });
        assert_eq!(utf16_range_of("a needle, 😀 needle", "needle", 2), Some((13, 6)), "UTF-16 units: the emoji counts 2");
        assert_eq!(utf16_range_of("needle", "needle", 1), Some((0, 6)));
        assert_eq!(utf16_range_of("needle", "needle", 2), None);
        assert_eq!(utf16_range_of("needle", "needle", 0), None);
    }

    #[test]
    fn hold_and_mouse_presses_are_validated_and_paired() {
        let batch = parse(&json!([
            {"type":"hold","key":"space","ms":800},
            {"type":"hold","key":"cmd+shift+a","ms":0},
            {"type":"mouse_down","ref":"e3"},
            {"type":"mouse_down","x":5,"y":6,"button":"right"},
            {"type":"wait","ms":600},
            {"type":"mouse_up","x":40,"y":6},
            {"type":"mouse_up","x":5,"y":6,"button":"right"}
        ]))
        .unwrap();
        assert_eq!(batch[0], Action::Hold { key: "space".into(), ms: 800 });
        assert!(parse(&json!([{"type":"hold","key":"shift","ms":0},{"type":"hold","key":"Cmd","ms":5},{"type":"hold","key":"cmd+ü","ms":5}])).is_ok(), "bare modifiers; the layout is checked when sent");
        assert_eq!(batch[3], Action::MouseDown { reference: None, x: Some(5.0), y: Some(6.0), button: Button::Right });
        assert_eq!(batch.iter().map(Action::kind).collect::<Vec<_>>(), ["hold", "hold", "mouse_down", "mouse_down", "wait", "mouse_up", "mouse_up"]);
        for (batch, want) in [
            (json!([{"type":"hold","key":"a","ms":5001}]), "Action 0 (hold): hold is at most 5000 ms"),
            (json!([{"type":"hold","key":"hyper+a","ms":10}]), "modifier"),
            (json!([{"type":"hold","keys":"a","ms":10}]), "unknown field"),
            (json!([{"type":"hold","key":"a"}]), "ms"),
            (json!([{"type":"hold","key":"shift+hyper","ms":10}]), "unknown key"),
            (json!([{"type":"mouse_down"}]), "ref, or x and y"),
            (json!([{"type":"mouse_up","x":1e9,"y":1}]), "range"),
            (json!([{"type":"mouse_down","ref":"e1"}]), "Action 0 (mouse_down): no mouse_up of Left after it"),
            (json!([{"type":"mouse_up","ref":"e1"}]), "Action 0 (mouse_up): no mouse_down of Left before it"),
            (json!([{"type":"mouse_down","ref":"e1"},{"type":"mouse_up","ref":"e1","button":"right"}]), "Action 1 (mouse_up)"),
            (json!([{"type":"mouse_down","ref":"e1"},{"type":"mouse_down","ref":"e2"},{"type":"mouse_up","ref":"e1"}]), "Action 1 (mouse_down): Left is already down"),
            (json!([{"type":"mouse_down","ref":"e1"},{"type":"click","ref":"e2"},{"type":"mouse_up","ref":"e1"}]), "Action 1 (click): Left is held by a mouse_down"),
        ] {
            let error = parse(&batch).unwrap_err();
            assert!(error.contains(want), "{batch} → {error}");
        }
    }

    #[test]
    fn drags_take_a_path_and_modifiers() {
        let batch = parse(&json!([
            {"type":"drag","path":[[1,2],[3,4],[5,6]],"button":"right","modifiers":["shift"]},
            {"type":"drag","from":{"ref":"e1"},"to":{"ref":"e2"}},
            {"type":"scroll","x":1,"y":1,"dy":2,"modifiers":["cmd"]}
        ]))
        .unwrap();
        let points = drag_points(&batch[0]).unwrap();
        assert_eq!(points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>(), [(Some(1.0), Some(2.0)), (Some(3.0), Some(4.0)), (Some(5.0), Some(6.0))]);
        assert_eq!(drag_points(&batch[1]).unwrap()[1].reference.as_deref(), Some("e2"));
        let long: Vec<_> = (0..33).map(|i| json!([i, i])).collect();
        for (batch, want) in [
            (json!([{"type":"drag","path":long}]), "2 to 32"),
            (json!([{"type":"drag","path":[[1,2]]}]), "2 to 32"),
            (json!([{"type":"drag","path":[[1,2],[1e9,2]]}]), "range"),
            (json!([{"type":"drag","from":{"ref":"e1"}}]), "from and to, or path"),
            (json!([{"type":"drag","from":{"ref":"e1"},"to":{"ref":"e2"},"path":[[1,2],[3,4]]}]), "from and to, or path"),
            (json!([{"type":"drag","path":[[1,2],[3,4]],"modifiers":["hyper"]}]), "modifier"),
            (json!([{"type":"scroll","x":1,"y":1,"dy":1,"modifiers":["hyper"]}]), "modifier"),
        ] {
            let error = parse(&batch).unwrap_err();
            assert!(error.contains(want), "{batch} → {error}");
        }
    }

    #[test]
    fn paste_combos_are_recognised() {
        let combo = |keys| parse_combo(keys).map(|(flags, code)| pastes(flags, code)).unwrap();
        assert!(combo("cmd+v") && combo("cmd+shift+v") && combo("cmd+opt+shift+v") && combo("cmd+alt+v"));
        assert!(!combo("v") && !combo("ctrl+v") && !combo("cmd+ctrl+v") && !combo("cmd+c") && !combo("shift+v"));
    }

    #[test]
    fn password_fields_are_recognised_and_typing_rechecks_after_tab_or_return() {
        assert!(secure_field("AXTextField", "AXSecureTextField"), "NSSecureTextField and web password inputs");
        assert!(secure_field("AXSecureTextField", ""));
        assert!(!secure_field("AXTextField", "AXSearchField") && !secure_field("AXTextArea", ""));
        assert!(secure_refusal("e4").contains("pandacode_computer_handoff"));
        let pieces = |text: &'static str, multiline| {
            let (mut rest, mut out) = (text, Vec::new());
            while !rest.is_empty() {
                let (piece, after) = next_piece(rest, multiline);
                out.push(piece);
                rest = after;
            }
            out
        };
        assert_eq!(pieces("user\tpass\nok", false), ["user\t", "pass\n", "ok"]);
        assert_eq!(pieces("plain", false), ["plain"]);
        assert!(pieces("", false).is_empty());
        assert_eq!(pieces("line 1\nline 2\r\nline 3\tx", true), ["line 1\nline 2\r\nline 3\t", "x"], "in a text area only Tab re-checks");
        assert!(field_of("AXTextArea", "", true).multiline && field_of("AXWebArea", "", true).multiline);
        assert!(!field_of("AXTextField", "", true).multiline && !field_of("AXComboBox", "", true).multiline, "Return can submit a one-line field");
        assert!(!field_of("AXGroup", "", false).multiline);
        assert_eq!(field_of("AXTextField", "AXSecureTextField", true), Field { secure: true, multiline: false });
    }

    #[test]
    fn a_multi_line_field_takes_any_text_in_one_insert() {
        assert!(inserts_whole("a\n\tb\r\n", true), "Returns and Tabs are characters in a text area");
        assert!(inserts_whole("plain", false));
        assert!(!inserts_whole("user\tpass", false) && !inserts_whole("go\n", false), "they move focus or submit elsewhere: typed as keys");
    }

    #[test]
    fn only_text_entering_keys_need_a_readable_focus() {
        let enters = |keys: &str| parse_combo(keys).map(|(flags, code)| enters_text(flags, code)).unwrap();
        assert!(enters("a") && enters("shift+a") && enters("space") && enters("1") && enters("cmd+v") && enters("opt+e"));
        assert!(!enters("cmd+s") && !enters("ctrl+a") && !enters("return") && !enters("tab") && !enters("escape") && !enters("left") && !enters("delete"));
    }

    #[test]
    fn only_keys_that_leave_a_password_field_are_sent_to_it() {
        let allowed = |keys: &str| parse_combo(keys).map(|(flags, code)| secure_key_allowed(flags, code)).unwrap();
        assert!(!allowed("a") && !allowed("h") && !allowed("shift+a"), "characters");
        assert!(!allowed("cmd+v") && !secure_key_allowed(COMMAND, 9), "a paste (code 9)");
        assert!(!allowed("return") && !secure_key_allowed(0, 36), "Return submits what is there");
        assert!(!allowed("cmd+a") && !allowed("delete") && !allowed("ctrl+tab") && !allowed("cmd+escape"));
        assert!(allowed("tab") && secure_key_allowed(0, 48));
        assert!(allowed("shift+tab") && secure_key_allowed(SHIFT, 48));
        assert!(allowed("escape") && secure_key_allowed(0, 53));
        assert!(secure_key_refusal("h").contains("pandacode_computer_handoff"));
    }

    #[test]
    fn scroll_rounds_away_from_zero() {
        assert_eq!([scroll_lines(0.3), scroll_lines(-0.2), scroll_lines(0.0), scroll_lines(2.4), scroll_lines(-2.6)], [1, -1, 0, 2, -3]);
    }

    #[test]
    fn utf16_chunks_keep_surrogate_pairs() {
        let text = "abc😀def👍🏽g".repeat(5);
        let chunks = utf16_chunks(&text, 4);
        assert!(chunks.iter().all(|c| c.len() <= 4 && String::from_utf16(c).is_ok()), "{chunks:?}");
        assert_eq!(chunks.concat(), text.encode_utf16().collect::<Vec<_>>());
        assert_eq!(utf16_chunks("😀😀", 3), vec![vec![0xD83D, 0xDE00], vec![0xD83D, 0xDE00]]);
        assert!(utf16_chunks("", 16).is_empty());
    }
}
