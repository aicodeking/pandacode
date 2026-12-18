//! PandaDive's wire actions (`POST /v1/pandadive/step`, 0..1 fractions of the screenshot) as
//! PandaCode computer calls in window points. Pure, so every mapping is tested.
use serde_json::{json, Value};

/// PandaDive scrolls in pixels; `pandacode_computer_act` in lines. About ten pixels a line, as
/// a wheel line is on macOS. ponytail: one global ratio; tune it if scrolls overshoot.
const PX_PER_LINE: f64 = 10.0;
const MAX_LINES: f64 = 100.0;
/// `act`'s longest wait; a longer PandaDive wait becomes several.
const MAX_WAIT_MS: u64 = 30_000;
/// Browsers whose address bar takes ⌘L, where an `open_url` is typed.
const BROWSERS: [&str; 11] = [
    "com.apple.Safari", "com.apple.SafariTechnologyPreview", "com.google.Chrome", "com.google.Chrome.canary", "org.mozilla.firefox",
    "com.microsoft.edgemac", "com.brave.Browser", "company.thebrowser.Browser", "com.operasoftware.Opera", "com.vivaldi.Vivaldi", "com.kagi.kagimacOS",
];

/// What one step's batch asks PandaCode to do.
#[derive(Debug, PartialEq)]
pub(crate) enum Plan {
    /// One `pandacode_computer_act` batch (window points).
    Act(Vec<Value>),
    /// `pandacode_computer_app launch`, then drive that app.
    Launch(String),
    /// Type the URL into the browser's address bar (only when the target is a browser).
    OpenUrl(String),
    /// The model's answer to a question; the run ends.
    Answer(String),
    /// The goal finished (`success`) or is impossible; the run ends.
    Done { success: bool, text: String },
    /// A local tool kind (shell, files…): not run inside a PandaDive run.
    Tool(String),
}

/// The window a step acts on, from the snapshot header (`mac::header`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Window {
    pub name: String,
    pub bundle: String,
    pub width: f64,
    pub height: f64,
}

/// "Name (bundle) window \"Title\", WxH points; x,y are window points …": the app, bundle and
/// size. The size is the last match, so a window title that mimics it cannot move it.
pub(crate) fn window(header: &str) -> Option<Window> {
    let line = header.lines().next()?;
    // The bundle id is the parenthesis right before " window": an app name may hold its own.
    let close = line.find(") window ")?;
    let open = line[..close].rfind(" (")?;
    let size = regex::Regex::new(r", (\d+)x(\d+) points; x,y are window points").ok()?;
    let found = size.captures_iter(line).last()?;
    let (width, height) = (found[1].parse::<f64>().ok()?, found[2].parse::<f64>().ok()?);
    (width > 0.0 && height > 0.0).then(|| Window { name: line[..open].to_owned(), bundle: line[open + 2..close].to_owned(), width, height })
}

pub(crate) fn is_browser(bundle: &str) -> bool {
    BROWSERS.contains(&bundle)
}

/// A fraction (0..1) as window points.
fn at(action: &Value, x: &str, y: &str, window: &Window) -> Option<(f64, f64)> {
    let fx = action[x].as_f64().filter(|v| v.is_finite())?.clamp(0.0, 1.0);
    let fy = action[y].as_f64().filter(|v| v.is_finite())?.clamp(0.0, 1.0);
    // Keep the point inside the window: 1.0 is its far edge, which belongs to nothing.
    Some(((fx * window.width).min(window.width - 1.0).max(0.0).round(), (fy * window.height).min(window.height - 1.0).max(0.0).round()))
}

/// "Command" → "cmd" and the other names `act`'s key parser takes.
fn key_name(name: &str, v2: bool) -> String {
    let lower = name.trim().to_lowercase();
    match lower.as_str() {
        "command" => "cmd",
        "control" => "ctrl",
        "option" | "alt" => "opt",
        "enter" => "return",
        "esc" => "escape",
        // v2's Delete is forward delete; PandaCode's "delete" is Backspace.
        "delete" if v2 => "forwarddelete",
        "arrowleft" => "left",
        "arrowright" => "right",
        "arrowup" => "up",
        "arrowdown" => "down",
        _ => return lower,
    }
    .to_owned()
}

/// An `open_url` PandaCode will type: https with a host, no spaces or control characters.
/// Super Fast replies are not checked by Bambooed, so this is checked here too.
pub(crate) fn safe_url(url: &str) -> bool {
    url.len() <= 4096
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && tauri::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| h.contains('.')) && u.username().is_empty() && u.password().is_none())
}

fn modifiers(action: &Value) -> Vec<String> {
    action["modifiers"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|m| key_name(m, true)).collect()
}

/// Lines from PandaDive pixels, never 0 for a nonzero scroll.
fn lines(px: f64) -> f64 {
    let lines = (px / PX_PER_LINE).round().clamp(-MAX_LINES, MAX_LINES);
    if lines == 0.0 && px != 0.0 { px.signum() } else { lines }
}

/// One wire action as `act` actions, or a [`Plan`] that is not an act. Err: unreadable.
fn act_actions(action: &Value, window: &Window, v2: bool) -> Result<Vec<Value>, Option<Plan>> {
    let kind = action["kind"].as_str().unwrap_or_default();
    let point = || at(action, "x", "y", window).ok_or(None);
    let click = |button: &str, count: u8| -> Result<Vec<Value>, Option<Plan>> {
        let (x, y) = point()?;
        let mut click = json!({"type":"click","x":x,"y":y});
        if button != "left" {
            click["button"] = json!(button);
        }
        if count > 1 {
            click["count"] = json!(count);
        }
        let mods = modifiers(action);
        if !mods.is_empty() {
            click["modifiers"] = json!(mods);
        }
        Ok(vec![click])
    };
    match kind {
        "left_click" | "click" => click("left", 1),
        "double_click" => click("left", 2),
        "triple_click" => click("left", 3),
        "right_click" => click("right", 1),
        "middle_click" => click("middle", 1),
        "move" => point().map(|(x, y)| vec![json!({"type":"hover","x":x,"y":y})]),
        "drag" => {
            let start = point()?;
            let end = at(action, "x2", "y2", window).ok_or(None)?;
            let via: Vec<(f64, f64)> = action["path"].as_array().into_iter().flatten().filter_map(|p| at(&json!({"x":p[0],"y":p[1]}), "x", "y", window)).take(20).collect();
            let mut drag = if via.is_empty() {
                json!({"type":"drag","from":{"x":start.0,"y":start.1},"to":{"x":end.0,"y":end.1}})
            } else {
                let path: Vec<[f64; 2]> = std::iter::once(start).chain(via).chain(std::iter::once(end)).map(|(x, y)| [x, y]).collect();
                json!({"type":"drag","path":path})
            };
            let mods = modifiers(action);
            if !mods.is_empty() {
                drag["modifiers"] = json!(mods);
            }
            Ok(vec![drag])
        }
        "type" => {
            let text = action["text"].as_str().filter(|t| !t.is_empty()).ok_or(None)?;
            let mut out = vec![json!({"type":"type","text":text})];
            if action["submit"] == true {
                out.push(json!({"type":"key","keys":"return"}));
            }
            Ok(out)
        }
        "key" => {
            let keys: Vec<String> = action["keys"].as_array().ok_or(None)?.iter().filter_map(Value::as_str).map(|k| key_name(k, v2)).collect();
            if keys.is_empty() {
                return Err(None);
            }
            Ok(vec![json!({"type":"key","keys":keys.join("+")})])
        }
        "scroll" => {
            let (x, y) = if action.get("x").is_some() { point()? } else { ((window.width / 2.0).round(), (window.height / 2.0).round()) };
            // PandaDive: negative dy scrolls down, negative dx scrolls left. `act`: positive dy
            // scrolls down, negative dx scrolls left.
            let (dy, dx) = (action["dy"].as_f64().unwrap_or(0.0), action["dx"].as_f64().unwrap_or(0.0));
            let mut scroll = json!({"type":"scroll","x":x,"y":y});
            if dy != 0.0 {
                scroll["dy"] = json!(-lines(dy));
            }
            if dx != 0.0 {
                scroll["dx"] = json!(lines(dx));
            }
            if dy == 0.0 && dx == 0.0 {
                return Err(None);
            }
            Ok(vec![scroll])
        }
        "wait" => {
            let mut ms = (action["seconds"].as_f64().unwrap_or(1.0).clamp(0.2, 60.0) * 1000.0) as u64;
            let mut waits = Vec::new();
            while ms > 0 {
                waits.push(json!({"type":"wait","ms":ms.min(MAX_WAIT_MS)}));
                ms = ms.saturating_sub(MAX_WAIT_MS);
            }
            Ok(waits)
        }
        "open_app" => Err(action["name"].as_str().map(|name| Plan::Launch(name.to_owned()))),
        "open_url" => Err(action["url"].as_str().filter(|url| safe_url(url)).map(|url| Plan::OpenUrl(url.to_owned()))),
        "answer" => Err(Some(Plan::Answer(action["text"].as_str().unwrap_or_default().to_owned()))),
        "done" => Err(Some(Plan::Done { success: action["status"] == "success", text: action["text"].as_str().unwrap_or_default().to_owned() })),
        "" => Err(None),
        other => Err(Some(Plan::Tool(other.to_owned()))),
    }
}

/// A step's batch (`actions`, else `action`) as one plan. Screen actions merge into one act;
/// anything else ends the batch (the server only batches type and key after a plain click).
/// `v2`: the request sent `actions_v2` (Standard), where Delete is forward delete; Super Fast
/// answers in v1, where it is Backspace.
pub(crate) fn plan(reply: &Value, window: &Window, v2: bool) -> Plan {
    let batch: Vec<&Value> = match reply["actions"].as_array().filter(|a| !a.is_empty()) {
        Some(list) => list.iter().collect(),
        None => vec![&reply["action"]],
    };
    let mut acts = Vec::new();
    for action in batch {
        match act_actions(action, window, v2) {
            Ok(more) => acts.extend(more),
            Err(other) if acts.is_empty() => return other.unwrap_or_else(|| Plan::Act(vec![json!({"type":"wait","ms":200})])),
            Err(_) => break,
        }
    }
    Plan::Act(acts)
}

/// The history label of a batch: kinds and short arguments, never typed text.
pub(crate) fn label(reply: &Value) -> String {
    let batch: Vec<&Value> = match reply["actions"].as_array().filter(|a| !a.is_empty()) {
        Some(list) => list.iter().collect(),
        None => vec![&reply["action"]],
    };
    batch
        .iter()
        .map(|a| {
            let kind = a["kind"].as_str().unwrap_or("?");
            match kind {
                "key" => format!("key {}", a["keys"].as_array().map(|k| k.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("+")).unwrap_or_default()),
                "type" => format!("type {} chars{}", a["text"].as_str().map_or(0, |t| t.chars().count()), if a["submit"] == true { " + Return" } else { "" }),
                "open_app" => format!("open_app {}", a["name"].as_str().unwrap_or_default()),
                "open_url" => format!("open_url {}", a["url"].as_str().unwrap_or_default()),
                "scroll" => format!("scroll {}", a["dy"]),
                "wait" => format!("wait {}s", a["seconds"]),
                _ if a.get("x").is_some() => format!("{kind} {:.2},{:.2}", a["x"].as_f64().unwrap_or(0.0), a["y"].as_f64().unwrap_or(0.0)),
                _ => kind.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ports PandaDive's loop check: the same batch again and again gets a Note, then a Warning
/// in the history the model reads, then stops the run.
#[derive(Debug, Default, Clone)]
pub(crate) struct Repeats {
    last: String,
    count: u32,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Nudge {
    None,
    Note,
    Warning,
    Stop,
}

impl Repeats {
    /// Counts `label` (waits never count: waiting for a page is no loop).
    pub(crate) fn see(&mut self, label: &str) -> Nudge {
        if label.starts_with("wait") {
            return Nudge::None;
        }
        if label == self.last {
            self.count += 1;
        } else {
            self.last = label.to_owned();
            self.count = 1;
        }
        match self.count {
            3 => Nudge::Note,
            5 => Nudge::Warning,
            n if n >= 7 => Nudge::Stop,
            _ => Nudge::None,
        }
    }
}
