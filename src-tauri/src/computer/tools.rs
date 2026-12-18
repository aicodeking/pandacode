//! Agent tools for computer use. Listed only on macOS with the Settings toggle on, so a turn
//! without them carries no extra tool bytes.
use serde_json::{json, Value};
use std::{
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};

use super::activity::Failure;
use crate::agent_tools::{spec, validate_spec};
use crate::providers::{ToolHandler, ToolHost};

/// Tools that need no harness approval (so Plan mode allows them): status and snapshot only
/// read (the per-app approval still gates a snapshot), handoff only asks the user.
pub const READ_ONLY: [&str; 3] = ["pandacode_computer_status", "pandacode_computer_snapshot", "pandacode_computer_handoff"];
const PREFIX: &str = "pandacode_computer_";
pub const STOPPED: &str = "The user stopped computer use. Wait for the user's next turn.";
pub const TURNED_OFF: &str = "Computer use was turned off in Settings.";
pub const TASK_STOPPED: &str = "Task has stopped.";
const NO_SCREENSHOTS: &str = "Screenshots are turned off in Settings → Tools → Computer use; use mode tree (the accessibility tree) instead.";

/// How long a computer tool's call may run, declared on its definition (`catalog`) for the
/// hosts. Computer calls wait on the user inside the handler (an app approval up to 120 s, a
/// handoff up to 280 s), so they get that wait plus room for the work; status keeps the
/// hosts' 60 s. The handoff's 300 s matches Claude Code, which drops an HTTP MCP call after
/// 300 s without data.
pub(super) fn tool_timeout(name: &str) -> Duration {
    match name {
        "pandacode_computer_handoff" | crate::pandadive::TOOL => Duration::from_secs(300),
        "pandacode_computer_snapshot" | "pandacode_computer_act" | "pandacode_computer_app" => Duration::from_secs(150),
        _ => Duration::from_secs(60),
    }
}

/// How long one computer call may take in all, from when the host received it: the
/// harness's approval wait, the app approval and the work. Under Claude Code's 300 s.
pub const CALL_BUDGET: Duration = Duration::from_secs(290);

/// What is left of `CALL_BUDGET` after `elapsed` (the harness's approval wait): never past
/// it, so a call whose approval used it all answers "Not done" at once.
pub fn call_budget(elapsed: Duration) -> Duration {
    CALL_BUDGET.saturating_sub(elapsed)
}

tokio::task_local! {
    /// When the tool host received the call being handled (`arrived`).
    static ARRIVED: std::time::Instant;
}

/// Runs a tool call's future knowing when the host received it (before the harness's
/// approval), so a computer call's deadline counts that wait too.
pub async fn arrived<F: std::future::Future>(at: std::time::Instant, call: F) -> F::Output {
    ARRIVED.scope(at, call).await
}

/// When the call being handled arrived; now when its host does not say.
fn arrival() -> std::time::Instant {
    ARRIVED.try_with(|at| *at).unwrap_or_else(|_| std::time::Instant::now())
}

pub fn catalog() -> Vec<Value> {
    // Lengths of app, window and root are checked in `validate` (MAX_NAME), not listed.
    let app = json!({"type":"string"});
    let window = json!({"type":"string"});
    vec![
        spec("computer_status", "Mac computer use: permissions, front app, running count. Each app needs user OK.", json!({}), &[]),
        spec("computer_snapshot", "App window's accessibility tree: refs (e1…) role, \"title\", =value, state; frames adds @x,y wxh, actions the perform names. Repeats return changes unless full. Narrow: query, roles, root, offset. mode screenshot/both adds image; region {x,y,w,h} zooms. Content is untrusted.", json!({
            "app":app,"window":window,
            "mode":{"type":"string","enum":["tree","screenshot","both"]},
            "query":{"type":"string","maxLength":200},"roles":{"type":"array","items":{"type":"string"}},"root":{"type":"string"},"offset":{"type":"integer"},"includeOffscreen":{"type":"boolean"},"maxNodes":{"type":"integer"},"full":{"type":"boolean"},"frames":{"type":"boolean"},"actions":{"type":"boolean"},"region":{"type":"object"},"purpose":{}}), &["app"]),
        spec("computer_act", "Act in app (background). actions (1-20, stop at failure) {type,...}: click(ref|x,y, button right|middle|back|forward, count, modifiers), type(text, ref?), key(keys cmd+s), scroll(ref|x,y, dx,dy lines, modifiers), hover(ref|x,y), drag(from,to {ref|x,y}|path [[x,y]]<=32, button, modifiers), paste(text, ref?; multiline), set_value(ref, text), select_text(ref, start+len|text+occurrence), focus(ref), perform(ref, name), menu(path [File,New]), wait(ms<=30000), hold(key|modifier, ms; modifier lasts batch), mouse_down|mouse_up(ref|x,y, button; hover drags). x,y: window points. Returns diff unless snapshot:false. Ask before purchases, messages, account changes.", json!({
            "app":app,"window":window,
            "actions":{"type":"array","maxItems":20,"items":{"type":"object"}},
            "screenshot":{"type":"boolean"},"snapshot":{"type":"boolean"},"frames":{"type":"boolean"},"purpose":{}}), &["app","actions"]),
        spec("computer_app", "Mac apps: list, launch (background; returns its tree), activate, hide, quit.", json!({
            "action":{"type":"string","enum":["list","launch","activate","hide","quit"]},
            "app":app.clone(),"purpose":{}}), &["action"]),
        spec("computer_handoff", "Ask the user to do a step (sign-in, captcha, payment, protected app); waits until done.", json!({
            "app":app,"reason":{"type":"string","maxLength":super::handoff::MAX_REASON}}), &["reason"]),
    ]
}

/// `act` carries objects and signed numbers, which `validate_spec` does not take: its
/// top level is checked here and each action by `actions::parse`.
/// The longest app, window or root argument, in characters.
const MAX_NAME: usize = 200;

pub fn validate(name: &str, args: &Value) -> Result<(), String> {
    if let Some(app) = args.get("app").and_then(Value::as_str) {
        super::policy::app_query(app)?;
    }
    if let Some(key) = ["app", "window", "root"].into_iter().find(|key| args.get(*key).and_then(Value::as_str).is_some_and(|s| s.chars().count() > MAX_NAME)) {
        return Err(format!("Invalid argument: {key} is over {MAX_NAME} characters."));
    }
    if name == "pandacode_computer_handoff" && args.get("reason").and_then(Value::as_str).is_some_and(|r| r.trim().is_empty()) {
        return Err("reason is 1 to 300 characters.".into());
    }
    // `purpose` is listed untyped to keep the catalog small: any string (`approval::purpose`
    // cleans and cuts it), checked here and taken out before `validate_spec`.
    if args.get("purpose").is_some_and(|purpose| !purpose.is_string()) {
        return Err("Invalid argument: purpose".into());
    }
    if name == "pandacode_computer_snapshot" || name == "pandacode_computer_app" {
        // `region` is an object, which `validate_spec` does not take: checked here.
        let mut rest = args.clone();
        if let Some(object) = rest.as_object_mut() {
            object.remove("purpose");
            if let Some(region) = (name == "pandacode_computer_snapshot").then(|| object.remove("region")).flatten() {
                region_arg(&region)?;
            }
        }
        return validate_spec(&catalog(), name, &rest);
    }
    if name != "pandacode_computer_act" {
        return validate_spec(&catalog(), name, args);
    }
    let object = args.as_object().ok_or("Tool arguments must be an object.")?;
    if let Some(key) = object.keys().find(|k| !matches!(k.as_str(), "app" | "window" | "actions" | "screenshot" | "snapshot" | "frames" | "purpose")) {
        return Err(format!("Invalid argument: {key}"));
    }
    let short = |key: &str| object.get(key).is_none_or(|v| v.as_str().is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= MAX_NAME && !s.contains('\0')));
    if !object.contains_key("app") || !short("app") || !short("window") {
        return Err("app (and window) are short strings.".into());
    }
    if let Some(key) = ["screenshot", "snapshot", "frames"].into_iter().find(|key| object.get(*key).is_some_and(|v| !v.is_boolean())) {
        return Err(format!("Invalid argument: {key}"));
    }
    super::actions::parse(object.get("actions").ok_or("Missing argument: actions")?).map(|_| ())
}

/// A screenshot `region`: exactly x, y, w, h, finite numbers (whether it lies inside the
/// window is checked against the window, `capture::plan`).
fn region_arg(region: &Value) -> Result<(), String> {
    let object = region.as_object().filter(|object| object.len() == 4).ok_or("region is {x, y, w, h} in window points.")?;
    let numbers = ["x", "y", "w", "h"].iter().all(|key| object.get(*key).and_then(Value::as_f64).is_some_and(|n| n.is_finite() && n.abs() <= 100_000.0));
    if numbers { Ok(()) } else { Err("region is {x, y, w, h} in window points.".into()) }
}

/// `perform` takes the short action names a snapshot lists (`Press` for AXPress): an act's
/// perform names without the AX prefix get it back, so `actions::parse` checks the AX name.
/// Other arguments are unchanged.
fn ax_names(name: &str, mut args: Value) -> Value {
    if name != "pandacode_computer_act" {
        return args;
    }
    for action in args["actions"].as_array_mut().into_iter().flatten() {
        if action["type"] != "perform" {
            continue;
        }
        if let Some(short) = action["name"].as_str().filter(|n| !n.starts_with("AX") && !n.is_empty()) {
            action["name"] = json!(format!("AX{short}"));
        }
    }
    args
}

/// Add the computer tools when computer use is on (macOS only) and someone may be at the
/// Mac; otherwise `base` unchanged. `unattended_turn` is a scheduled or Connect turn
/// (`send_prompt`'s origin). The stop generation is taken now: once the stop hotkey
/// moves it, this turn's host refuses computer tools (the next turn gets a new host).
pub fn with_computer(base: Option<ToolHost>, app: tauri::AppHandle, session_id: String, stopped: Arc<AtomicBool>, unattended_turn: bool) -> Option<ToolHost> {
    let enabled = offered(super::switches().enabled, unattended_turn, || unattended(&app, &session_id));
    let generation = super::stop_generation();
    // PandaDive is offered only with the computer tools, and only while Bambooed is connected.
    let dive = enabled && crate::bambooed::connected();
    attach_with(base, enabled, dive, move |base| handler(base, app, session_id, stopped, generation))
}

/// Attaches computer tools to a run's host (never a cloud agent's: its checkout is on another
/// machine) and marks the run as holding them for the life of the returned guard, so
/// unattended steers are refused into it.
pub(crate) fn attach_run(host: Option<ToolHost>, app: tauri::AppHandle, session_id: &str, stopped: Arc<AtomicBool>, unattended_turn: bool, cloud: bool) -> (Option<ToolHost>, crate::turn_origin::ComputerRun) {
    let host = if cloud { host } else { with_computer(host, app, session_id.to_owned(), stopped, unattended_turn) };
    let run = crate::turn_origin::computer_run(session_id, has_computer_tools(host.as_ref()));
    (host, run)
}

/// The catalog a prewarmed spare is keyed and launched with. The composer asks for a spare, so
/// it carries the computer tool definitions an attended local turn of this task gets from
/// [`attach_run`] (same decision, same order), and that turn adopts it. An unattended or cloud
/// turn's catalog has no computer tools, so its warm key never matches such a spare. Adoption
/// rebinds the run's own host; until then the spare's computer calls are refused.
pub(crate) fn prewarm_catalog(base: Option<ToolHost>, app: &tauri::AppHandle, session_id: &str, cloud: bool) -> Option<ToolHost> {
    let enabled = !cloud && offered(super::switches().enabled, false, || unattended(app, session_id));
    spare_catalog(base, enabled, enabled && crate::bambooed::connected())
}

fn spare_catalog(base: Option<ToolHost>, enabled: bool, dive: bool) -> Option<ToolHost> {
    attach_with(base, enabled, dive, |_| Arc::new(|_, _| Box::pin(async { Err("Computer tools start with the turn.".to_string()) })))
}

/// The tool lists of a prewarmed spare and of a turn, `attended` or not, with computer use on.
#[cfg(test)]
pub(crate) fn spare_and_turn_tools(base: ToolHost, attended: bool) -> (Vec<Value>, Vec<Value>) {
    let spare = spare_catalog(Some(base.clone()), true, false).unwrap().tools;
    // Attended and on is `offered`'s macOS answer (`unattended_turns_get_no_computer_tools`);
    // unattended asks the real gate, which refuses on every platform.
    let enabled = attended || offered(true, true, || false);
    let turn = attach(Some(base), enabled, |base| base.unwrap().handler).unwrap().tools;
    (spare, turn)
}

/// Whether a run's admission marks it as holding computer tools until its host exists: only
/// when its host could get them (switch on, macOS, attended, not a cloud agent). The host's
/// own check ([`attach_run`]) then confirms or clears the mark.
pub(crate) fn admission_marks(origin: crate::turn_origin::Origin, cloud: bool) -> bool {
    admission_marks_with(origin, || cloud)
}

/// [`admission_marks`] asking `cloud` (which may lock the store) only when the switch is on.
pub(crate) fn admission_marks_with(origin: crate::turn_origin::Origin, cloud: impl FnOnce() -> bool) -> bool {
    offered(super::switches().enabled, origin.is_unattended(), || false) && !cloud()
}

fn has_computer_tools(host: Option<&ToolHost>) -> bool {
    host.is_some_and(|host| host.tools.iter().any(|tool| tool["name"].as_str().is_some_and(|name| name.starts_with(PREFIX))))
}

/// Fails closed: only an attended turn with the switch on, on macOS, gets the tools.
fn offered(on: bool, unattended_turn: bool, unattended_session: impl FnOnce() -> bool) -> bool {
    cfg!(target_os = "macos") && on && !unattended_turn && !unattended_session()
}

/// Sessions nobody watches at this Mac: a `pandacode serve` host, or a bot's conversation
/// (its thread, a detached one, or any worker of a team it leads, however the team started).
/// Asked only when computer use is on ([`offered`]); the store read runs off the Tokio core.
fn unattended(app: &tauri::AppHandle, session_id: &str) -> bool {
    use tauri::Manager;
    let owner = match app.try_state::<crate::AppState>() {
        Some(state) => crate::blocking_snapshot(|| match state.store.lock() {
            Ok(store) => bot_owner(&store, session_id),
            Err(_) => Err("store lock poisoned".to_string()),
        }),
        None => Err("no app state".to_string()),
    };
    unattended_from(crate::headless::active(), owner)
}

/// The bot a session's team climbs to; an unreadable owner or team chain is an error.
fn bot_owner(store: &crate::storage::Store, session_id: &str) -> Result<Option<()>, String> {
    crate::bots::owner_through_team(store, session_id).map(|owner| owner.map(|_| ()))
}

/// Fails closed: a lookup that did not answer counts as a bot's thread.
fn unattended_from<T, E>(headless: bool, owner: Result<Option<T>, E>) -> bool {
    headless || !matches!(owner, Ok(None))
}

/// Refuses every computer tool of a host made before the latest stop.
fn latched(host_generation: u64, now: u64) -> Result<(), String> {
    if host_generation == now { Ok(()) } else { Err(Failure::not_done(STOPPED).message) }
}

/// Screenshot requests while the Settings switch is off.
fn screenshot_refused(name: &str, args: &Value, allow_screenshots: bool) -> Result<(), String> {
    let wants = match name {
        "pandacode_computer_snapshot" => matches!(args["mode"].as_str(), Some("screenshot" | "both")),
        "pandacode_computer_act" => args["screenshot"].as_bool() == Some(true),
        _ => false,
    };
    if wants && !allow_screenshots { Err(Failure::refused(NO_SCREENSHOTS).message) } else { Ok(()) }
}

/// A computer tool's definition with its own timeout ([`tool_timeout`]) for the hosts.
fn with_timeout(mut tool: Value) -> Value {
    let timeout = tool_timeout(tool["name"].as_str().unwrap_or_default());
    tool[crate::agent_tools::TIMEOUT_FIELD] = timeout.as_secs().into();
    tool
}

#[cfg(test)]
fn attach(base: Option<ToolHost>, enabled: bool, handler: impl FnOnce(Option<ToolHost>) -> ToolHandler) -> Option<ToolHost> {
    attach_with(base, enabled, false, handler)
}

/// [`attach`], plus `pandacode_pandadive_run` when `dive` (Bambooed connected).
fn attach_with(base: Option<ToolHost>, enabled: bool, dive: bool, handler: impl FnOnce(Option<ToolHost>) -> ToolHandler) -> Option<ToolHost> {
    if !enabled {
        return base;
    }
    let mut own = catalog();
    if dive {
        own.push(crate::pandadive::spec());
    }
    let own = crate::design::listed(own).into_iter().map(with_timeout);
    let mut tools = base.as_ref().map_or_else(Vec::new, |host| host.tools.clone());
    let mut approval_tools = base.as_ref().map_or_else(Default::default, |host| host.approval_tools.clone());
    for tool in own {
        let name = tool["name"].as_str().unwrap_or_default();
        if !READ_ONLY.contains(&name) {
            approval_tools.insert(name.to_owned());
        }
        tools.push(tool);
    }
    Some(ToolHost { tools, approval_tools, handler: handler(base) })
}

fn handler(base: Option<ToolHost>, app: tauri::AppHandle, session_id: String, stopped: Arc<AtomicBool>, generation: u64) -> ToolHandler {
    // One handler per run: this run's first read of each app is whole, never a diff.
    #[cfg(target_os = "macos")]
    super::mac::new_run(&session_id);
    Arc::new(move |name, args| {
        let (base, app, session_id, stopped) = (base.clone(), app.clone(), session_id.clone(), stopped.clone());
        Box::pin(async move {
            // Read on the first poll, inside the host's `arrived` scope.
            let arrived = arrival();
            if name == crate::pandadive::TOOL {
                let call = Call { app, session: session_id, stopped, generation, arrived };
                return crate::pandadive::run_tool(&call, args).await;
            }
            if !name.starts_with(PREFIX) {
                return match base {
                    Some(base) => (base.handler)(name, args).await,
                    None => Err("Unknown PandaCode tool.".into()),
                };
            }
            Call { app, session: session_id, stopped, generation, arrived }.run(name, args).await
        })
    })
}

/// One turn's context for computer calls: its host's app, task, stop flag, stop generation,
/// and when the call being handled arrived. A PandaDive run makes its snapshots and acts
/// through [`Call::run`], so they get every check an agent's own calls get.
#[derive(Clone)]
pub(crate) struct Call {
    pub app: tauri::AppHandle,
    pub session: String,
    pub stopped: Arc<AtomicBool>,
    pub generation: u64,
    pub arrived: std::time::Instant,
}

impl Call {
    /// Whether this call must not go on (task stopped, stop hotkey, organization lock,
    /// switch off): the refusal an agent's own call would get.
    pub(crate) fn refused(&self) -> Result<super::Settings, String> {
        if self.stopped.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(Failure::not_done(TASK_STOPPED).message);
        }
        latched(self.generation, super::stop_generation())?;
        // A host made before the organization's lock came on (the lock also keeps
        // `settings().enabled` false, so new hosts get no tools).
        if super::managed::locked() {
            return Err(Failure::refused(super::managed::LOCKED).message);
        }
        let settings = super::settings();
        if !settings.enabled {
            return Err(Failure::not_done(TURNED_OFF).message);
        }
        Ok(settings)
    }

    /// A computer tool call (`pandacode_computer_*`) with all of its checks.
    pub(crate) async fn run(&self, name: String, args: Value) -> Result<Value, String> {
        let settings = self.refused()?;
        let (app, session_id) = (&self.app, &self.session);
        let args = ax_names(&name, args);
        let refused = validate(&name, &args).map_err(|e| (e, super::activity::Outcome::Failed)).and_then(|()| screenshot_refused(&name, &args, settings.allow_screenshots).map_err(|e| (e, super::activity::Outcome::Denied)));
        if let Err((error, outcome)) = refused {
            // A refused or invalid action is listed in the activity; a snapshot only read.
            // Bad arguments are a plain failure, never a refusal: no outcome prefix.
            let tool = match name.as_str() {
                "pandacode_computer_act" => Some("act"),
                "pandacode_computer_app" => Some("app"),
                _ => None,
            };
            if let Some(tool) = tool {
                super::activity::record_as(app, session_id, tool, args["app"].as_str().unwrap_or_default(), &error, outcome);
            }
            return Err(error);
        }
        dispatch(app.clone(), session_id.clone(), self.stopped.clone(), self.generation, self.arrived, name, args).await
    }
}

#[cfg(target_os = "macos")]
async fn dispatch(app: tauri::AppHandle, session_id: String, stopped: Arc<AtomicBool>, generation: u64, arrived: std::time::Instant, name: String, args: Value) -> Result<Value, String> {
    super::run::dispatch(app, session_id, stopped, generation, arrived, name, args).await
}
#[cfg(not(target_os = "macos"))]
async fn dispatch(_app: tauri::AppHandle, _session_id: String, _stopped: Arc<AtomicBool>, _generation: u64, _arrived: std::time::Instant, _name: String, _args: Value) -> Result<Value, String> {
    Err("Computer use needs macOS.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ToolHost {
        ToolHost {
            tools: vec![spec("other", "Another tool.", json!({}), &[])],
            approval_tools: ["pandacode_other".to_string()].into(),
            handler: Arc::new(|_, _| Box::pin(async { Ok(json!("base")) })),
        }
    }
    /// Bytes the harness sees: `tools/list` sends name, description and schema.
    fn wire(tools: &[Value]) -> usize {
        tools.iter().map(|t| serde_json::to_string(&json!({"name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]})).unwrap().len() + 1).sum::<usize>() + 1
    }

    #[test]
    fn disabled_is_a_noop() {
        let host = base();
        let before = (wire(&host.tools), host.approval_tools.clone(), Arc::as_ptr(&host.handler).cast::<()>());
        let after = attach(Some(host), false, |_| panic!("no handler when off")).unwrap();
        assert_eq!((wire(&after.tools), after.approval_tools.clone(), Arc::as_ptr(&after.handler).cast::<()>()), before);
        assert!(attach(None, false, |_| panic!()).is_none());
        assert!(!super::super::settings().enabled, "off by default, so with_computer returns base");
    }

    #[test]
    fn unattended_turns_get_no_computer_tools() {
        assert!(!offered(true, true, || false), "scheduled or Connect turn");
        assert!(!offered(true, false, || true), "headless host or bot thread");
        assert!(!offered(false, false, || false), "switch off");
        assert_eq!(offered(true, false, || false), cfg!(target_os = "macos"), "attended and on");
    }

    #[test]
    fn unattended_fails_closed_when_the_bot_owner_lookup_fails() {
        assert!(!unattended_from::<(), &str>(false, Ok(None)), "no bot owns it: attended");
        assert!(unattended_from::<(), &str>(false, Ok(Some(()))), "a bot's thread");
        assert!(unattended_from::<(), _>(false, Err("store lock poisoned")), "an error counts as unattended");
        assert!(unattended_from::<(), &str>(true, Ok(None)), "a headless host");
    }

    /// A bot-led team stays a bot's even when someone here made the team attended: its workers
    /// never get computer tools, so an unattended bot steer the lead relays reaches none.
    #[test]
    fn a_bot_led_teams_workers_get_no_computer_tools() {
        use crate::turn_origin::{set_team, team_launch_origin, Origin};
        let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let root = std::env::temp_dir().join(format!("pandacode-bot-computer-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let input = crate::bots::BotInput { name: "Scout".into(), provider: "claude".into(), model: "default".into(), mode: "full".into(), ..Default::default() };
        let bot = crate::bots::create(&store, &input, &root).unwrap();
        let (lead, _) = crate::bots::thread_session(&store, &bot, "web", "thread-1", "Team").unwrap();
        let worker = store.create_session(&bot.project_id, "claude", "default", "full").unwrap().id;
        store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'w1',?2)", [&lead, &worker]).unwrap();
        set_team(&lead, Origin::Attended);
        assert_eq!(team_launch_origin(&lead, &worker), Origin::Attended, "the composer made the team attended");
        assert!(unattended_from(false, bot_owner(&store, &worker)), "but the worker is the bot's");
        assert!(!offered(true, false, || unattended_from(false, bot_owner(&store, &worker))), "no computer tools");
        let plain = store.create_session(&bot.project_id, "claude", "default", "full").unwrap().id;
        assert!(!unattended_from(false, bot_owner(&store, &plain)), "a non-bot task is unaffected");
        store.db.execute_batch("DROP TABLE architect_workers").unwrap();
        assert!(unattended_from(false, bot_owner(&store, &plain)), "an unreadable team chain fails closed");
        crate::turn_origin::forget_session(&lead);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `source` without whitespace, so rustfmt's line breaks, indents and spacing don't matter.
    fn squash(source: &str) -> String {
        source.split_whitespace().collect()
    }

    /// The squashed `{…}` body of the item whose head starts with `head`, by brace matching.
    fn body(source: &str, head: &str) -> String {
        let source = squash(source);
        let start = source.find(&squash(head)).unwrap_or_else(|| panic!("{head} not found"));
        let open = start + source[start..].find('{').unwrap();
        let mut depth = 0;
        for (i, c) in source[open..].char_indices() {
            depth += match c { '{' => 1, '}' => -1, _ => 0 };
            if depth == 0 {
                return source[open..=open + i].to_owned();
            }
        }
        panic!("{head}: unbalanced braces")
    }

    #[test]
    fn source_scans_ignore_formatting() {
        assert_eq!(body("fn  f(\n    a: u8,\n) {\n    g(a, {\n        origin,\n    });\n}\nfn h() {}", "fn f("), "{g(a,{origin,});}");
    }

    #[test]
    fn has_computer_tools_reads_the_host() {
        assert!(!has_computer_tools(None));
        assert!(!has_computer_tools(Some(&base())));
        let host = attach(Some(base()), true, |_| Arc::new(|_, _| Box::pin(async { Ok(json!("computer")) })));
        assert!(has_computer_tools(host.as_ref()));
    }

    #[test]
    fn scheduled_and_connect_sends_are_unattended() {
        let sources = [
            ("schedules/firing.rs", include_str!("../schedules/firing.rs")),
            ("remote/host.rs", include_str!("../remote/host.rs")),
            ("remote/start.rs", include_str!("../remote/start.rs")),
            ("remote/methods/tools.rs", include_str!("../remote/methods/tools.rs")),
            ("remote/methods/projects.rs", include_str!("../remote/methods/projects.rs")),
            ("remote/methods/composer.rs", include_str!("../remote/methods/composer.rs")),
        ];
        for (file, source) in sources {
            let source = squash(source);
            assert!(!source.contains("crate::send_message("), "{file} must use send_prompt(.., Origin::Unattended)");
            let calls: Vec<_> = source.split("crate::send_prompt(").skip(1).filter(|call| !call.starts_with('"')).collect();
            assert!(!calls.is_empty(), "{file}");
            for call in calls {
                // The call's own closing parenthesis: a schedule passes the future on instead of awaiting it here.
                let mut depth = 1;
                let end = call.find(|c| { depth += match c { '(' => 1, ')' => -1, _ => 0 }; depth == 0 })
                    .unwrap_or_else(|| panic!("{file}: {call:.80}"));
                let args = call[..end].trim_end_matches(',');
                assert!(args.ends_with(",crate::turn_origin::Origin::Unattended"), "{file}: {call:.80}");
            }
        }
    }

    /// An unattended send to a team thread reaches every launch of that run as unattended,
    /// and turns an agent tool starts in another task are unattended.
    #[test]
    fn unattended_sends_carry_into_team_runs_and_agent_started_turns() {
        let lib = include_str!("../lib.rs");
        let send = body(lib, "pub(crate) async fn send_prompt(");
        let team = &send[send.find("architect::architect_start_from(").expect("the team branch keeps the origin")..];
        let args = team[..team.find(".await").unwrap()].trim_end_matches(')').trim_end_matches(',');
        assert!(args.ends_with(",origin"), "{team:.200}");
        let launch = body(lib, "pub(crate) fn launch_team_task<");
        assert!(launch.contains("turn_origin::queued_launch_origin(&admission.parent,&session_id,queued)"), "every team launch (lead follow-ups, workers) reads the run's origin");
        let maintenance = body(lib, "pub(crate) fn launch_team_maintenance<");
        assert!(regex::Regex::new(r"OperationAdmission\{[^}]*[{,]origin[,}]").unwrap().is_match(&maintenance), "{maintenance}");
        let agent = body(include_str!("../turn_launch.rs"), "pub(crate) async fn launch_agent_started(");
        assert!(agent.contains("origin:Origin::Unattended"));
        let tools = squash(include_str!("../agent_tools.rs"));
        let start = &tools[tools.find(r#""pandacode_start_task"|"pandacode_send_message"=>{"#).unwrap()..];
        assert!(start[..start.find(r#"json!({"taskId""#).unwrap()].contains("crate::launch_agent_started("), "start_task and send_message launch unattended");
        let architect = include_str!("../architect.rs");
        let from = body(architect, "pub(crate) async fn architect_start_from(");
        assert!(from.find("crate::turn_origin::set_team(&session_id,origin)").unwrap() < from.find("crate::launch_team_task(").unwrap(), "the origin is set before the run's first launch");
        let bots_and_connect = body(architect, "pub(crate) async fn architect_start_in_project(");
        assert!(regex::Regex::new(r"expected_project,Origin::Unattended,?\)").unwrap().is_match(&bots_and_connect), "bot and Connect team starts are unattended");
        assert!(crate::turn_origin::team_unattended("a team nobody at this Mac started"), "fails closed");
    }

    #[test]
    fn enabled_adds_five_tools_within_budget() {
        let host = attach(Some(base()), true, |_| Arc::new(|_, _| Box::pin(async { Ok(json!("computer")) }))).unwrap();
        let names: Vec<_> = host.tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["pandacode_other", "pandacode_computer_status", "pandacode_computer_snapshot", "pandacode_computer_act", "pandacode_computer_app", "pandacode_computer_handoff"]);
        assert!(!host.approval_tools.contains("pandacode_computer_status"));
        assert!(!host.approval_tools.contains("pandacode_computer_handoff"), "handoff only asks the user");
        assert!(!host.approval_tools.contains("pandacode_computer_snapshot"), "snapshots only read, so Plan mode allows them");
        assert!(["pandacode_other", "pandacode_computer_act", "pandacode_computer_app"].iter().all(|n| host.approval_tools.contains(*n)));
        let bytes = wire(&crate::design::listed(catalog()));
        println!("computer catalog: {bytes} B");
        // frames, actions and region added about 150 B; hold and mouse_down/up fit by trimming
        // wording; drag paths, scroll/drag modifiers and modifier holds raised the cap to
        // 2600 B, leaving room for a `purpose` param.
        assert!(bytes <= 2600, "computer catalog is {bytes} B");
    }

    /// PandaDive is listed only with the computer tools and Bambooed connected (`dive`); it acts,
    /// so it needs the harness's approval and Plan mode refuses it, and it gets the handoff's 300 s.
    #[test]
    fn pandadive_rides_the_computer_tools_only_when_connected() {
        let handler = |_| -> ToolHandler { Arc::new(|_, _| Box::pin(async { Ok(json!("computer")) })) };
        let off = attach_with(Some(base()), true, false, handler).unwrap();
        assert!(!off.tools.iter().any(|t| t["name"] == crate::pandadive::TOOL));
        assert!(attach_with(Some(base()), false, true, |_| panic!("no handler when off")).unwrap().tools.iter().all(|t| t["name"] != crate::pandadive::TOOL));
        let on = attach_with(Some(base()), true, true, handler).unwrap();
        let tool = on.tools.iter().find(|t| t["name"] == crate::pandadive::TOOL).expect("listed");
        assert!(on.approval_tools.contains(crate::pandadive::TOOL) && !READ_ONLY.contains(&crate::pandadive::TOOL));
        assert_eq!(crate::agent_tools::tool_timeout(tool), Duration::from_secs(300));
        assert!(Duration::from_secs(300) > CALL_BUDGET, "the run stops inside the call budget");
        let bytes = wire(std::slice::from_ref(tool));
        assert!(bytes < 900, "{bytes} B");
    }

    #[test]
    fn purpose_is_an_optional_string_on_the_prompting_tools() {
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"TextEdit","purpose":"Read the draft"})).is_ok());
        assert!(validate("pandacode_computer_app", &json!({"action":"launch","app":"TextEdit","purpose":"Open it"})).is_ok());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"purpose":"Save"})).is_ok());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"purpose":7})).is_err());
        assert!(validate("pandacode_computer_app", &json!({"action":"launch","app":"TextEdit","region":{"x":0,"y":0,"w":1,"h":1}})).is_err(), "region stays snapshot-only");
        assert!(validate("pandacode_computer_handoff", &json!({"reason":"Sign in","purpose":"x"})).is_err());
    }

    #[test]
    fn validates_arguments() {
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"TextEdit","mode":"both","maxNodes":200})).is_ok());
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"TextEdit","mode":"video"})).is_err());
        assert!(validate("pandacode_computer_snapshot", &json!({})).is_err());
        assert!(validate("pandacode_computer_app", &json!({"action":"quit","app":"TextEdit"})).is_ok());
        assert!(validate("pandacode_computer_app", &json!({"action":"delete"})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"scroll","x":5,"y":5,"dy":-3}],"screenshot":true})).is_ok());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"hover","ref":"e4"},{"type":"hover","x":5,"y":5}]})).is_ok());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"hover","x":5}]})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"menu","path":["File","New"]}]})).is_ok());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[]})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit"})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"actions":[{"type":"wait","ms":1}]})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"extra":1})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"screenshot":"yes"})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"snapshot":false})).is_ok());
        assert!(validate("pandacode_computer_act", &json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"snapshot":"no"})).is_err());
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"Safari","roles":["button","link"],"root":"e12","offset":400,"includeOffscreen":true})).is_ok());
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"Safari","roles":"button"})).is_err());
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"Safari","offset":-1})).is_err());
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"x".repeat(201)})).is_err(), "app is still at most 200 characters");
        assert!(validate("pandacode_computer_snapshot", &json!({"app":"Safari","window":"w".repeat(201)})).is_err());
        assert!(validate("pandacode_computer_app", &json!({"action":"launch","app":"x".repeat(201)})).is_err());
    }

    #[test]
    fn computer_definitions_carry_their_own_timeouts() {
        let host = attach(Some(base()), true, |_| Arc::new(|_, _| Box::pin(async { Ok(json!("computer")) }))).unwrap();
        let timeout = |name: &str| crate::agent_tools::tool_timeout(host.tools.iter().find(|t| t["name"] == name).unwrap());
        assert_eq!(timeout("pandacode_computer_handoff"), Duration::from_secs(300));
        assert_eq!(timeout("pandacode_computer_act"), Duration::from_secs(150));
        assert_eq!(timeout("pandacode_computer_status"), Duration::from_secs(60));
        assert_eq!(timeout("pandacode_other"), crate::agent_tools::DEFAULT_TOOL_TIMEOUT, "other tools keep the default");
    }

    #[test]
    fn computer_calls_outlast_their_waits_for_the_user() {
        assert_eq!(tool_timeout("pandacode_computer_handoff"), Duration::from_secs(300));
        assert!(super::super::handoff::TIMEOUT < tool_timeout("pandacode_computer_handoff"), "the wait ends before the call");
        for name in ["pandacode_computer_snapshot", "pandacode_computer_act", "pandacode_computer_app"] {
            assert_eq!(tool_timeout(name), Duration::from_secs(150), "{name} waits up to 120 s for an approval");
        }
        for name in ["pandacode_computer_status", "pandacode_preview_file", "pandacode_other", ""] {
            assert_eq!(tool_timeout(name), Duration::from_secs(60), "{name} is unchanged");
        }
    }

    #[test]
    fn the_harness_approval_wait_comes_out_of_the_calls_budget() {
        assert_eq!(call_budget(Duration::ZERO), CALL_BUDGET);
        assert_eq!(call_budget(Duration::from_secs(200)), Duration::from_secs(90));
        assert_eq!(call_budget(Duration::from_secs(288)), Duration::from_secs(2), "never past the budget");
        assert_eq!(call_budget(Duration::from_secs(900)), Duration::ZERO);
        for elapsed in [0, 100, 285, 289, 290, 298, 400] {
            let elapsed = Duration::from_secs(elapsed);
            assert!(elapsed.max(CALL_BUDGET) >= elapsed + call_budget(elapsed), "{elapsed:?}: the call ends by 290 s, or at once");
        }
        assert!(CALL_BUDGET < Duration::from_secs(300), "inside Claude Code's 300 s");
    }

    #[tokio::test]
    async fn a_call_knows_when_its_host_received_it() {
        let at = std::time::Instant::now() - Duration::from_secs(30);
        assert_eq!(arrived(at, async { arrival() }).await, at);
        assert!(arrival() > at, "outside a host's scope it is now");
    }

    #[test]
    fn bad_arguments_are_plain_failures() {
        for (name, args) in [("pandacode_computer_act", json!({"app":"TextEdit","actions":[{"type":"wait","ms":1}],"extra":1})), ("pandacode_computer_app", json!({"action":"delete"})), ("pandacode_computer_act", json!({"app":"../x","actions":[{"type":"wait","ms":1}]}))] {
            let error = validate(name, &args).unwrap_err();
            assert_eq!(super::super::activity::body(&error), error, "no outcome prefix: {error}");
        }
    }

    #[test]
    fn stop_latches_until_a_new_host() {
        let _serial = super::super::PENDING_TESTS.blocking_lock();
        let host = super::super::stop_generation();
        assert!(latched(host, host).is_ok());
        super::super::stop_all();
        let error = latched(host, super::super::stop_generation()).unwrap_err();
        assert_eq!(error, format!("Not done: {STOPPED}"));
        let next_turn = super::super::stop_generation();
        assert!(latched(next_turn, next_turn).is_ok(), "a new turn's host is allowed again");
    }

    #[test]
    fn screenshot_switch_and_handoff_and_paths() {
        assert!(screenshot_refused("pandacode_computer_snapshot", &json!({"mode":"both"}), false).unwrap_err().starts_with("Refused: Screenshots are turned off"));
        assert!(screenshot_refused("pandacode_computer_snapshot", &json!({"mode":"screenshot"}), false).is_err());
        assert!(screenshot_refused("pandacode_computer_act", &json!({"screenshot":true}), false).is_err());
        assert!(screenshot_refused("pandacode_computer_snapshot", &json!({"mode":"tree"}), false).is_ok());
        assert!(screenshot_refused("pandacode_computer_act", &json!({"screenshot":true}), true).is_ok());
        assert!(validate("pandacode_computer_handoff", &json!({"reason":"Sign in to your bank","app":"Safari"})).is_ok());
        assert!(validate("pandacode_computer_handoff", &json!({"app":"Safari"})).is_err());
        assert!(validate("pandacode_computer_handoff", &json!({"reason":"x".repeat(301)})).is_err());
        assert!(validate("pandacode_computer_handoff", &json!({"reason":"   "})).is_err(), "a blank reason is refused before any activity entry");
        assert!(validate("pandacode_computer_app", &json!({"action":"launch","app":"/Applications/Calculator.app"})).is_err());
        assert!(validate("pandacode_computer_act", &json!({"app":"../x","actions":[{"type":"wait","ms":1}]})).is_err());
    }
}
