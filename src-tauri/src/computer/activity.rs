//! What agents did with the computer, for the activity list in Settings: one entry per act
//! batch, app action, handoff or refusal (policy, the user's denial, an invalid batch),
//! newest first. A snapshot that runs is left out (it only reads), but one that is blocked
//! by policy, denied or stopped while waiting for the user's OK is listed.
//! Event `computer-activity` carries each entry as it is added. Each entry is also appended,
//! off the hot path, as one JSON line to `<app data>/computer-activity.jsonl` (0600, rotated at
//! 1 MB to one `.1`), with typed and set text redacted; the newest 50 are read back at startup.
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    sync::{mpsc, Mutex, MutexGuard, OnceLock},
};
use tauri::Emitter;

use super::actions::{Action, Button};

pub const MAX_ENTRIES: usize = 200;
const MAX_SUMMARY: usize = 120;
/// Typed text shown in a summary, at most.
const MAX_QUOTE: usize = 24;

/// How an entry ended: `ok` stays on the wire as `outcome == "ok"`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    Failed,
    /// A policy or the user refused it.
    Denied,
    /// Stopped, or a handoff the user did not finish.
    NotDone,
}

/// Agent-facing prefixes: the user said no or did not answer in time.
pub const DENIED: &str = "Denied: ";
/// Stopped, out of time, turned off, or a handoff the user did not finish.
pub const NOT_DONE: &str = "Not done: ";
/// A policy or safety refusal (protected app, password field, open menu…).
pub const REFUSED: &str = "Refused: ";
const PREFIXES: [&str; 3] = [DENIED, NOT_DONE, REFUSED];

/// `message` without its outcome prefix, if it has one.
pub fn body(message: &str) -> &str {
    PREFIXES.iter().find_map(|prefix| message.strip_prefix(prefix)).unwrap_or(message)
}

/// Why an action did not run, with how the activity list shows it. Set where the refusal
/// or stop happens, so the outcome never depends on the message's words. Every message that
/// is not a real failure starts with one stable prefix (`DENIED`, `NOT_DONE`, `REFUSED`),
/// which the window classifies by; real failures carry none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub outcome: Outcome,
    pub message: String,
}
impl Failure {
    /// `message` under `prefix`, replacing any prefix it already had.
    fn with(outcome: Outcome, prefix: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        Self { outcome, message: format!("{prefix}{}", body(&message)) }
    }
    /// The user said no, or did not answer the prompt in time.
    pub fn denied(message: impl Into<String>) -> Self {
        Self::with(Outcome::Denied, DENIED, message)
    }
    /// Stopped (task, hotkey, turned off), the call's deadline, a handoff not finished.
    pub fn not_done(message: impl Into<String>) -> Self {
        Self::with(Outcome::NotDone, NOT_DONE, message)
    }
    /// A policy or safety refusal; listed as denied in the activity.
    pub fn refused(message: impl Into<String>) -> Self {
        Self::with(Outcome::Denied, REFUSED, message)
    }
    /// The same failure with `context` before its message, after the outcome prefix.
    pub fn prefixed(self, context: &str) -> Self {
        let prefix = &self.message[..self.message.len() - body(&self.message).len()];
        Self { message: format!("{prefix}{context}{}", body(&self.message)), ..self }
    }
    /// This failure, come with a stop (`why`): a refusal or the user's no keeps its outcome;
    /// anything else is not done for the stop's reason, not for the error the stop caused.
    pub fn during_stop(self, why: &str) -> Self {
        if self.outcome == Outcome::Denied { self } else { Self::not_done(why) }
    }
    /// The message without its outcome prefix.
    pub fn body(&self) -> &str {
        body(&self.message)
    }
}
/// A plain error is a failure.
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { outcome: Outcome::Failed, message }
    }
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    pub session_id: String,
    pub task_title: Option<String>,
    pub agent: String,
    pub app: String,
    pub summary: String,
    pub ok: bool,
    pub outcome: Outcome,
}

static ENTRIES: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

fn entries() -> MutexGuard<'static, VecDeque<Entry>> {
    ENTRIES.lock().unwrap_or_else(|p| p.into_inner())
}

fn push(entry: Entry) {
    let mut entries = entries();
    entries.push_front(entry);
    entries.truncate(MAX_ENTRIES);
}

/// Newest first, with the log's newest entries read in on the first call (never in tests,
/// which must not read the user's log). That read is file IO: call this off the async
/// runtime. The list's lock is not held while reading, so the writer goes on recording.
pub fn list() -> Vec<Entry> {
    static LOADED: Mutex<bool> = Mutex::new(false);
    load_once(&LOADED, || log_path().filter(|_| !cfg!(test)).map(|path| load(&path, LOADED_AT_START)).unwrap_or_default());
    entries().iter().cloned().collect()
}

/// Runs `read` and merges what it returns until one run succeeds. A read that panics is
/// caught and counts as empty for this call, and the next call tries again (a `Once` would
/// stay poisoned and make every later call panic).
fn load_once(loaded: &Mutex<bool>, read: impl FnOnce() -> Vec<Entry>) {
    let mut done = loaded.lock().unwrap_or_else(|p| p.into_inner());
    if *done {
        return;
    }
    if let Ok(entries_read) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
        merge_loaded(&mut entries(), entries_read);
        *done = true;
    }
}

/// An entry as its log line keeps it, to match a recorded entry with one read back.
fn logged(entry: &Entry) -> (u64, &str, &str, String, Outcome) {
    (entry.at, &entry.agent, &entry.app, redacted(&entry.summary), entry.outcome)
}

/// Puts entries read from the log behind those recorded while it was read. The writer
/// appends each entry to the log after adding it to the list, so one recorded during the
/// read may be in both: those read back are dropped (`logged` matches them; `redacted` is
/// idempotent, so a read-back summary matches the recorded one).
fn merge_loaded(entries: &mut VecDeque<Entry>, loaded: Vec<Entry>) {
    let recorded: Vec<_> = entries.iter().map(logged).collect();
    let older: Vec<Entry> = loaded.into_iter().filter(|entry| !recorded.contains(&logged(entry))).collect();
    entries.extend(older);
    entries.truncate(MAX_ENTRIES);
}

pub const LOG_FILE: &str = "computer-activity.jsonl";
/// The log is moved to `.1` (replacing the older one) before it would pass this.
const MAX_LOG_BYTES: u64 = 1 << 20;
const LOADED_AT_START: usize = 50;

/// One line of the log. No session id, task title, typed or pasted text, or screenshot.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Line {
    time: u64,
    agent: String,
    app: String,
    tool: String,
    outcome: Outcome,
    summary: String,
}

fn log_path() -> Option<PathBuf> {
    crate::crash_guard::app_data_dir().map(|dir| dir.join(LOG_FILE))
}

fn rotated(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    name.into()
}

/// The summary with every quoted span cut out: typed or set text (which `quoted` wraps in
/// “…”) and agent text a failure echoes with `{:?}` ("…", `\"` escapes skipped). An unclosed
/// quote (the summary was clipped inside it) is cut to the end.
pub(super) fn redacted(summary: &str) -> String {
    let mut out = String::new();
    let mut rest = summary;
    while let Some(open) = rest.find(['“', '"']) {
        out.push_str(&rest[..open]);
        let curly = rest[open..].starts_with('“');
        out.push_str(if curly { "“…”" } else { "\"…\"" });
        let body = &rest[open + if curly { '“'.len_utf8() } else { 1 }..];
        rest = if curly { body.find('”').map_or("", |close| &body[close + '”'.len_utf8()..]) } else { straight_end(body) };
    }
    out.push_str(rest);
    out
}

/// What follows the straight quote closing `body` (escaped quotes skipped); "" when unclosed.
fn straight_end(body: &str) -> &str {
    let mut chars = body.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => return &body[at + 1..],
            _ => {}
        }
    }
    ""
}

/// Appends `entry` as one line, moving a full log to `.1` first. 0600 on Unix.
fn append(path: &Path, entry: &Entry, tool: &str) -> std::io::Result<()> {
    let line = Line { time: entry.at, agent: entry.agent.clone(), app: entry.app.clone(), tool: tool.to_string(), outcome: entry.outcome, summary: redacted(&entry.summary) };
    let mut bytes = serde_json::to_vec(&line)?;
    bytes.push(b'\n');
    if std::fs::metadata(path).is_ok_and(|m| m.len() + bytes.len() as u64 > MAX_LOG_BYTES) {
        std::fs::rename(path, rotated(path))?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).read(true).append(true);
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = options.mode(0o600).open(path)?;
        // A file made before (or by someone else) is narrowed too.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file
    };
    #[cfg(not(unix))]
    let file = options.open(path)?;
    // A torn last line (a crash mid-write) ends here, so it does not swallow this entry.
    if torn(&file)? {
        bytes.insert(0, b'\n');
    }
    (&file).write_all(&bytes)
}

/// Whether the file is not empty and its last byte is not a newline.
fn torn(file: &std::fs::File) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    let mut last = [0u8];
    let mut file = file;
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

/// The newest `max` entries of the log (and its `.1`), newest first; unreadable lines (bad
/// JSON or UTF-8) skipped, each file split on its own, so a torn end of `.1` stays apart.
fn load(path: &Path, max: usize) -> Vec<Entry> {
    let read = |path: &Path| std::fs::read(path).unwrap_or_default();
    let (old, new) = (read(&rotated(path)), read(path));
    old.split(|&b| b == b'\n')
        .chain(new.split(|&b| b == b'\n'))
        .rev()
        .filter_map(|line| serde_json::from_slice::<Line>(line).ok())
        .take(max)
        .map(|line| Entry { at: line.time, session_id: String::new(), task_title: None, agent: line.agent, app: line.app, summary: line.summary, ok: line.outcome == Outcome::Ok, outcome: line.outcome })
        .collect()
}

/// At most `max` characters, an ellipsis marking a cut.
fn clip_to(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_string(),
    }
}
fn clip(text: &str) -> String {
    clip_to(text, MAX_SUMMARY)
}

/// An entry waiting for its task lookup.
struct Pending {
    app: tauri::AppHandle,
    entry: Entry,
    /// For the log: "act", "app", "handoff", or "" when the caller did not say.
    tool: &'static str,
}

/// One writer thread takes entries in the order they were recorded, so the list stays newest
/// first; its task lookup never makes a caller wait on the store.
fn writer() -> Option<&'static mpsc::Sender<Pending>> {
    static WRITER: OnceLock<Option<mpsc::Sender<Pending>>> = OnceLock::new();
    WRITER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<Pending>();
            let spawned = std::thread::Builder::new().name("computer-activity".into()).spawn(move || {
                for Pending { app, mut entry, tool } in receiver {
                    (entry.task_title, entry.agent) = super::approval::task(&app, &entry.session_id);
                    push(entry.clone());
                    // A failed write is logged; the tool never fails for it.
                    if let Some(path) = log_path() {
                        if let Err(error) = append(&path, &entry, tool) {
                            eprintln!("Computer use: could not write {}: {error}", path.display());
                        }
                    }
                    let _ = app.emit("computer-activity", entry);
                }
            });
            spawned.inspect_err(|error| eprintln!("Computer use: no activity writer: {error}")).ok().map(|_| sender)
        })
        .as_ref()
}

/// Adds an entry for `session` from `tool` ("act", "app"…), which the log keeps, and tells the window.
pub fn record_as(app: &tauri::AppHandle, session: &str, tool: &'static str, target: &str, summary: &str, outcome: Outcome) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    let entry = Entry { at, session_id: session.to_string(), task_title: None, agent: String::new(), app: target.to_string(), summary: clip(summary.trim()), ok: outcome == Outcome::Ok, outcome };
    if let Some(writer) = writer() {
        let _ = writer.send(Pending { app: app.clone(), entry, tool });
    }
}

/// "⌘⇧S" for "cmd+shift+s".
fn combo(keys: &str) -> String {
    keys.split('+')
        .map(|part| match part.trim().to_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => "⌘".to_string(),
            "shift" => "⇧".into(),
            "alt" | "option" | "opt" => "⌥".into(),
            "ctrl" | "control" => "⌃".into(),
            "fn" => "fn ".into(),
            key if key.chars().count() == 1 => key.to_uppercase(),
            key => {
                let mut chars = key.chars();
                chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
            }
        })
        .collect()
}

/// A key as the activity shows it (`combo`). A single character without ⌘, ⌃ or ⌥ is typed
/// text, so it is quoted for the log to redact; chords and named keys (Return, Down) stay.
fn key(keys: &str) -> String {
    let parts: Vec<String> = keys.split('+').map(|part| part.trim().to_lowercase()).collect();
    let chord = parts.iter().any(|part| matches!(part.as_str(), "cmd" | "command" | "meta" | "super" | "ctrl" | "control" | "alt" | "option" | "opt"));
    let single = parts.last().is_some_and(|last| last.chars().count() == 1);
    if single && !chord { quoted(&combo(keys)) } else { combo(keys) }
}

/// Typed or set text in “…”; curly quotes inside become straight ones, so `redacted` finds
/// where it ends.
pub(super) fn quoted(text: &str) -> String {
    let line: String = text.chars().map(|c| if c.is_control() { ' ' } else if matches!(c, '“' | '”') { '"' } else { c }).collect();
    format!("“{}”", clip_to(line.trim(), MAX_QUOTE))
}

fn spot(reference: &Option<String>, x: Option<f64>, y: Option<f64>) -> String {
    match (reference, x, y) {
        (Some(r), _, _) => r.clone(),
        (None, Some(x), Some(y)) => format!("{},{}", x.round(), y.round()),
        _ => String::new(),
    }
}

fn button_name(button: Button) -> &'static str {
    match button {
        Button::Left => "left",
        Button::Right => "right",
        Button::Middle => "middle",
        Button::Back => "back",
        Button::Forward => "forward",
    }
}

/// One action as the user reads it. Pasted text is never shown; text for a password field is
/// refused before it runs, so it never reaches a summary.
fn phrase(action: &Action) -> String {
    match action {
        Action::Click { reference, x, y, button, count, modifiers } => {
            let verb = match (button, count.unwrap_or(1)) {
                (Button::Right, _) => "right-clicked",
                (Button::Middle, _) => "middle-clicked",
                (Button::Back, _) => "back-clicked",
                (Button::Forward, _) => "forward-clicked",
                (_, 2) => "double-clicked",
                (_, 3) => "triple-clicked",
                _ => "clicked",
            };
            let held = if modifiers.is_empty() { String::new() } else { format!(" holding {}", modifiers.join("+")) };
            format!("{verb} {}{held}", spot(reference, *x, *y))
        }
        Action::Type { text: t, .. } => format!("typed {}", quoted(t)),
        Action::Key { keys } => format!("pressed {}", key(keys)),
        Action::Scroll { reference, x, y, .. } => format!("scrolled at {}", spot(reference, *x, *y)),
        Action::Hover { reference, x, y } => format!("hovered {}", spot(reference, *x, *y)),
        Action::Drag { .. } => match crate::computer::actions::drag_points(action).as_deref() { Ok([from, .., to]) => format!("dragged {} to {}", spot(&from.reference, from.x, from.y), spot(&to.reference, to.x, to.y)), _ => "dragged".into() },
        Action::Paste { text: t, .. } => format!("pasted {} characters", t.chars().count()),
        Action::SetValue { reference, text: t } => format!("set {reference} to {}", quoted(t)),
        Action::SelectText { reference, .. } => format!("selected text in {reference}"),
        Action::Focus { reference } => format!("focused {reference}"),
        Action::Perform { reference, name } => format!("{name} on {reference}"),
        Action::Wait { ms } => format!("waited {ms} ms"),
        Action::Menu { path } => format!("chose {}", path.join(" > ")),
        Action::Hold { key, ms } => format!("held {} for {ms} ms", self::key(key)),
        Action::MouseDown { reference, x, y, button } => format!("pressed the {} button at {}", button_name(*button), spot(reference, *x, *y)),
        Action::MouseUp { reference, x, y, button } => format!("released the {} button at {}", button_name(*button), spot(reference, *x, *y)),
    }
}

/// An act batch for the activity list, e.g. "Clicked e5, typed “hi” in TextEdit": the
/// actions that ran, then the one that failed. Clipped by `record_as`.
pub fn describe(actions: &[Action], ran: usize, failure: Option<(usize, &str)>, app: &str) -> String {
    let done: Vec<String> = actions.iter().take(ran).map(phrase).collect();
    let mut text = if done.is_empty() { String::new() } else { format!("{} in {app}", done.join(", ")) };
    if let Some((index, error)) = failure {
        let kind = actions.get(index).map_or("action", Action::kind);
        text = if text.is_empty() { format!("{kind} failed in {app}: {error}") } else { format!("{text}; then {kind} failed: {error}") };
    }
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_200() {
        let entry = |i: usize| Entry { at: i as u64, session_id: "s".into(), task_title: None, agent: "Agent".into(), app: "TextEdit".into(), summary: format!("act {i}"), ok: true, outcome: Outcome::Ok };
        for i in 0..250 {
            push(entry(i));
        }
        let entries = list();
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert_eq!(entries[0].summary, "act 249", "newest first");
        assert!(entries.iter().all(|e| e.at >= 50));
        let wire = serde_json::to_value(&entries[0]).unwrap();
        assert!(wire["sessionId"].is_string() && wire["taskTitle"].is_null() && wire["ok"] == true && wire["outcome"] == "ok");
        assert_eq!(clip(&"x".repeat(400)).chars().count(), MAX_SUMMARY + 1);
        let outcomes: Vec<_> = [Outcome::Ok, Outcome::Failed, Outcome::Denied, Outcome::NotDone].iter().map(|o| serde_json::to_value(o).unwrap()).collect();
        assert_eq!(outcomes, ["ok", "failed", "denied", "not_done"]);
    }

    #[test]
    fn a_failed_first_load_is_retried_and_never_poisons_later_calls() {
        let loaded = Mutex::new(false);
        let reads = std::cell::Cell::new(0);
        load_once(&loaded, || {
            reads.set(reads.get() + 1);
            panic!("unreadable log")
        });
        assert!(!*loaded.lock().unwrap(), "a panicking read does not count as loaded");
        load_once(&loaded, || {
            reads.set(reads.get() + 1);
            Vec::new()
        });
        load_once(&loaded, || panic!("loaded once: never read again"));
        assert_eq!(reads.get(), 2);
        assert!(*loaded.lock().unwrap());
    }

    #[test]
    fn every_refusal_and_stop_starts_with_its_prefix() {
        use crate::computer::{actions, handoff, policy, tools};
        assert_eq!(Failure::denied("x").message, "Denied: x");
        assert_eq!(Failure::not_done("x").message, "Not done: x");
        assert_eq!((Failure::refused("x").message.as_str(), Failure::refused("x").outcome), ("Refused: x", Outcome::Denied));
        assert_eq!(Failure::from("Unknown ref e4").message, "Unknown ref e4", "a real failure has no prefix");
        assert_eq!(Failure::not_done(Failure::refused("x").message).message, "Not done: x", "re-wrapped: one prefix, the new one");
        assert_eq!(Failure::refused("x").prefixed("Typing stopped: ").message, "Refused: Typing stopped: x", "context goes after the prefix");
        assert_eq!(Failure::from("gone").prefixed("Not run: ").message, "Not run: gone");
        assert_eq!(Failure::refused("x").body(), "x");
        let known = [
            (Failure::not_done(tools::STOPPED).message, NOT_DONE),
            (Failure::not_done(tools::TURNED_OFF).message, NOT_DONE),
            (Failure::not_done(actions::MENU_SLOW).message, NOT_DONE),
            (Failure::refused(policy::EXTENSION_REFUSAL).message, REFUSED),
            (Failure::refused(actions::UNCONFIRMED_FOCUS).message, REFUSED),
            (Failure::refused(actions::secure_refusal("e4")).message, REFUSED),
            (Failure::refused(actions::secure_key_refusal("a")).message, REFUSED),
            (handoff::result(super::super::approval::Outcome::Answer(false), std::time::Duration::ZERO), NOT_DONE),
            (handoff::result(super::super::approval::Outcome::TimedOut, std::time::Duration::ZERO), NOT_DONE),
            (handoff::result(super::super::approval::Outcome::Stopped, std::time::Duration::ZERO), NOT_DONE),
        ];
        for (message, prefix) in known {
            assert!(message.starts_with(prefix), "{message}");
        }
        assert!(!handoff::result(super::super::approval::Outcome::Answer(true), std::time::Duration::ZERO).starts_with(NOT_DONE));
        // No path builds a refusal or stop around the constructors; only the user's answer is denied.
        let sources = [
            ("computer.rs", include_str!("../computer.rs")),
            ("run.rs", include_str!("run.rs")),
            ("tools.rs", include_str!("tools.rs")),
            ("handoff.rs", include_str!("handoff.rs")),
            ("actions/menu.rs", include_str!("actions/menu.rs")),
            ("mac/act.rs", include_str!("mac/act.rs")),
            ("mac/mod.rs", include_str!("mac/mod.rs")),
            ("approval.rs", include_str!("approval.rs")),
        ];
        for (file, source) in sources {
            assert!(!source.contains(concat!("Failure", " {")), "{file} builds a Failure without a constructor");
            assert!(!source.contains(concat!("Outcome::", "Denied, message")) && !source.contains(concat!("Outcome::", "NotDone, message")), "{file}");
            if file != "approval.rs" {
                assert!(!source.contains(concat!("Failure::", "denied(")), "{file}: a policy refusal is Failure::refused");
            }
        }
    }

    #[test]
    fn act_summaries_read_like_sentences_without_pasted_text() {
        let batch = crate::computer::actions::parse(&serde_json::json!([
            {"type":"click","ref":"e5"},
            {"type":"type","text":"hi","ref":"e4"},
            {"type":"key","keys":"cmd+shift+s"},
            {"type":"menu","path":["File","Save As…"]},
            {"type":"paste","text":"secret clipboard text"},
            {"type":"type","text":"hunter2"},
            {"type":"click","x":10.4,"y":20,"count":2}
        ]))
        .unwrap();
        assert_eq!(describe(&batch[..2], 2, None, "TextEdit"), "Clicked e5, typed “hi” in TextEdit");
        let all = describe(&batch, 7, None, "TextEdit");
        assert!(all.contains("pressed ⌘⇧S, chose File > Save As…, pasted 21 characters, typed “hunter2”, double-clicked 10,20"), "{all}");
        assert!(!all.contains("secret clipboard"), "{all}");
        let failed = describe(&batch, 1, Some((1, "e4 is gone")), "Notes");
        assert_eq!(failed, "Clicked e5 in Notes; then type failed: e4 is gone");
        assert_eq!(describe(&batch, 0, Some((0, "no window")), "Notes"), "Click failed in Notes: no window");
        let long = describe(&[Action::Type { text: "a very long sentence that goes on and on".into(), reference: None }], 1, None, "TextEdit");
        assert_eq!(long, "Typed “a very long sentence tha…” in TextEdit");
        let held = crate::computer::actions::parse(&serde_json::json!([{"type":"hold","key":"shift+down","ms":800},{"type":"mouse_down","ref":"e3"},{"type":"mouse_up","x":40,"y":6.4}])).unwrap();
        assert_eq!(describe(&held, 3, None, "Finder"), "Held ⇧Down for 800 ms, pressed the left button at e3, released the left button at 40,6 in Finder");
    }

    #[test]
    fn single_character_keys_reach_the_log_redacted_and_chords_stay() {
        let batch = crate::computer::actions::parse(&serde_json::json!([
            {"type":"key","keys":"a"},
            {"type":"key","keys":"shift+7"},
            {"type":"key","keys":"cmd+s"},
            {"type":"key","keys":"ctrl+alt+x"},
            {"type":"key","keys":"return"},
            {"type":"hold","key":"q","ms":200}
        ]))
        .unwrap();
        let line = redacted(&clip(&describe(&batch, 6, None, "Notes")));
        assert_eq!(line, "Pressed “…”, pressed “…”, pressed ⌘S, pressed ⌃⌥X, pressed Return, held “…” for 200 ms in Notes");
    }

    fn temp_log(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pandacode-activity-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(LOG_FILE)
    }

    fn entry(summary: String) -> Entry {
        Entry { at: 1, session_id: "secret-session".into(), task_title: Some("Private task".into()), agent: "Claude".into(), app: "TextEdit".into(), summary, ok: true, outcome: Outcome::Ok }
    }

    #[test]
    fn the_log_never_holds_typed_set_or_pasted_text() {
        let path = temp_log("redact");
        let batch = crate::computer::actions::parse(&serde_json::json!([
            {"type":"type","text":"hunter2 “quoted” rest","ref":"e4"},
            {"type":"set_value","ref":"e2","text":"card 4111"},
            {"type":"paste","text":"secret clipboard text"},
            {"type":"type","text":"a very long secret sentence that the clip cuts inside its quote, a very long secret sentence"}
        ]))
        .unwrap();
        let summary = clip(&describe(&batch, 4, None, "TextEdit"));
        assert!(summary.contains("hunter2"), "the in-memory list still quotes typed text: {summary}");
        append(&path, &entry(summary), "act").unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        for secret in ["hunter2", "quoted", "rest", "4111", "secret", "Private task", "secret-session"] {
            assert!(!written.contains(secret), "{secret} in {written}");
        }
        let line: serde_json::Value = serde_json::from_str(written.trim()).unwrap();
        assert!(line["summary"].as_str().unwrap().starts_with("Typed “…”, set e2 to “…”, pasted 21 characters, typed “…” in"), "{line}");
        assert_eq!((line["tool"].as_str(), line["outcome"].as_str(), line["agent"].as_str(), line["app"].as_str()), (Some("act"), Some("ok"), Some("Claude"), Some("TextEdit")));
        assert_eq!(redacted("chose File > Rename “draft…"), "chose File > Rename “…”", "an unclosed quote is cut to the end");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_log_rotates_at_1_mb_and_the_newest_50_load_back() {
        let path = temp_log("rotate");
        let long = "x".repeat(MAX_SUMMARY);
        let mut written = 0;
        while !rotated(&path).exists() {
            let mut e = entry(format!("{written} {long}"));
            e.at = written;
            append(&path, &e, "act").unwrap();
            written += 1;
        }
        assert!(std::fs::metadata(rotated(&path)).unwrap().len() <= MAX_LOG_BYTES);
        assert_eq!(load(&path, 1)[0].at, written - 1, "the newest line is in the new file");
        let loaded = load(&path, LOADED_AT_START);
        assert_eq!(loaded.len(), LOADED_AT_START);
        assert!(loaded.windows(2).all(|pair| pair[0].at == pair[1].at + 1), "newest first, across the .1 file");
        assert_eq!((loaded[0].session_id.as_str(), loaded[0].ok, loaded[0].outcome), ("", true, Outcome::Ok));
        // Rotating again replaces the old .1: never more than two files.
        for _ in 0..written {
            append(&path, &entry(long.clone()), "act").unwrap();
        }
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 2);
        std::fs::write(&path, "not json\n").unwrap();
        assert!(load(&path, 5).len() <= 5, "a bad line is skipped");
        assert!(load(&temp_log("missing"), 5).is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_torn_last_line_does_not_swallow_the_next_entry() {
        let path = temp_log("torn");
        std::fs::write(&path, r#"{"time":1,"agent":"x""#).unwrap();
        let mut next = entry("after the tear".into());
        next.at = 2;
        append(&path, &next, "act").unwrap();
        let loaded = load(&path, 5);
        assert_eq!(loaded.iter().map(|e| (e.at, e.summary.as_str())).collect::<Vec<_>>(), [(2, "after the tear")]);
        // A torn end of the rotated file stays apart from the current file's first line.
        std::fs::write(rotated(&path), r#"{"time":1,"agent":"x""#).unwrap();
        std::fs::write(&path, std::fs::read(&path).unwrap().split(|&b| b == b'\n').nth(1).unwrap()).unwrap();
        assert_eq!(load(&path, 5).len(), 1, "the current file's first entry loads after a torn .1");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_entry_recorded_while_the_log_loads_is_kept_once() {
        let path = temp_log("merge");
        let mut older = entry("older".into());
        older.at = 1;
        append(&path, &older, "act").unwrap();
        // Recorded during the read: added to the list, then appended before the read got there.
        let mut during = entry("typed “secret” into Notes".into());
        during.at = 2;
        append(&path, &during, "act").unwrap();
        // And one whose append came after the read: in the list only.
        let mut after = entry("after".into());
        after.at = 3;
        let mut list = VecDeque::from([after.clone(), during.clone()]);
        merge_loaded(&mut list, load(&path, 5));
        let merged: Vec<(u64, &str)> = list.iter().map(|e| (e.at, e.summary.as_str())).collect();
        assert_eq!(merged, [(3, "after"), (2, "typed “secret” into Notes"), (1, "older")], "newest first, the read-back copy of 2 dropped");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_invalid_utf8_line_is_skipped_and_the_rest_load() {
        let path = temp_log("utf8");
        let mut first = entry("first".into());
        first.at = 1;
        append(&path, &first, "act").unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{\"time\":9,\"summary\":\"\xff\xfe\"}\n");
        std::fs::write(&path, bytes).unwrap();
        let mut last = entry("last".into());
        last.at = 3;
        append(&path, &last, "act").unwrap();
        let loaded: Vec<u64> = load(&path, 5).iter().map(|e| e.at).collect();
        assert_eq!(loaded, [3, 1], "the bad line alone is skipped");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_failed_write_is_an_error_not_a_panic() {
        let blocked = temp_log("blocked");
        std::fs::create_dir_all(&blocked).unwrap(); // a directory where the file should be
        assert!(append(&blocked, &entry("x".into()), "act").is_err());
        let _ = std::fs::remove_dir_all(blocked.parent().unwrap());
    }

    #[test]
    fn a_failed_select_texts_search_text_never_reaches_the_log() {
        let batch = vec![Action::Type { text: "hi".into(), reference: None }, Action::SelectText { reference: "e3".into(), start: None, len: None, text: Some("hunter2".into()), occurrence: None }];
        let error = format!("e3 does not hold {:?} (occurrence 1).", "hunter2");
        let line = redacted(&clip(&describe(&batch, 1, Some((1, &error)), "TextEdit")));
        assert!(!line.contains("hunter2"), "{line}");
        assert_eq!(line, "Typed “…” in TextEdit; then select_text failed: e3 does not hold \"…\" (occurrence 1).");
        let menu = redacted("Menu failed in Notes: No menu item \"pa\\\"ss\\\"word\" in File. Items: [Open]");
        assert_eq!(menu, "Menu failed in Notes: No menu item \"…\" in File. Items: [Open]", "escaped quotes stay inside");
        assert_eq!(redacted("select_text failed: does not hold \"hunter2…"), "select_text failed: does not hold \"…\"", "an unclosed quote is cut to the end");
        assert_eq!(redacted("e3 does not hold the given text (7 chars)."), "e3 does not hold the given text (7 chars).");
    }
}
