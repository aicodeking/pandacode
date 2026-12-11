//! Tool calls on macOS: resolve the app, check policy, ask the user, then do the native work
//! off the async runtime.
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::Instant,
};

use super::mac::{
    self, act,
    apps::{self, App},
    DEFAULT_NODES,
};
use super::activity::{self, Failure, Outcome};
use super::actions::Action;
use super::approval::{self, Scope};
use super::{focus, handoff, lease, policy};

const MAX_NODES: usize = 1500;
/// A call's own work stops this long before its host gives up on it (`tools::tool_timeout`),
/// so a batch never runs on after its result can no longer be delivered.
const CALL_MARGIN: std::time::Duration = std::time::Duration::from_secs(10);

/// Native work off the async runtime, inside an autorelease pool: AppKit calls
/// (NSWorkspace, NSRunningApplication, NSPasteboard) on a blocking thread would otherwise
/// leave their autoreleased objects to a pool that thread never drains.
async fn native<T: Send + 'static>(f: impl FnOnce() -> crate::Result<T> + Send + 'static) -> crate::Result<T> {
    crate::blocking(move || objc2::rc::autoreleasepool(|_| f())).await
}

fn string(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The app's policy refusal, naming it "Name (bundle)" when `name` is known.
fn allowed_app(name: &str, bundle: &str, pid: Option<i32>) -> Result<(), Failure> {
    let own = pid.is_some_and(|pid| pid as u32 == std::process::id());
    policy::denied_app(name, bundle, own, super::switches().allow_terminals).map_or(Ok(()), |reason| Err(Failure::refused(reason)))
}

/// Acts and app actions while nobody can see the screen.
pub(super) const LOCKED: &str = "The screen is locked or another user's session has the console: computer actions wait until the user is back at this Mac.";

/// Whether a call of tool `name` (`action` for the app tool) is refused because the user is
/// `away` (`apps::presence`: screen locked or session off the console). Acts and app
/// actions are; reads (status, snapshot, app list) and handoff stay allowed.
/// `away` is only asked for those.
fn locked_refusal(name: &str, action: Option<&str>, away: impl FnOnce() -> bool) -> Result<(), Failure> {
    let acts = name == "pandacode_computer_act" || (name == "pandacode_computer_app" && action != Some("list"));
    if acts && away() { Err(Failure::refused(LOCKED)) } else { Ok(()) }
}

/// `locked_refusal` now. Blocks on the window server.
fn present(name: &str, action: Option<&str>) -> Result<(), Failure> {
    locked_refusal(name, action, || apps::presence().1)
}

/// The call ran out of its own time: the agent may retry with less, so it is not a user stop.
pub(super) const OUT_OF_TIME: &str = "Ran out of time for this call; try again with fewer actions.";
const CANCELLED: &str = "The tool call was cancelled before it finished.";

/// When a call stops: its task stops, the stop hotkey moves the generation from the one
/// read when the call arrived, computer use is turned off, the host drops the call's future
/// (`Cancel`), or its deadline (`call_deadline`) passes.
#[derive(Clone)]
struct Stop {
    task: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
    generation: u64,
    /// `takeover::generation()` when the call arrived: a take over of its app (`bundle`)
    /// ends it without a stop.
    takeover: u64,
    /// The app the call works in, once `permit` checked it; unknown until then.
    bundle: Arc<std::sync::OnceLock<String>>,
    deadline: Instant,
}
impl Stop {
    /// Why the call must stop now, if it must: the user's stops come first, then a dropped
    /// call, then the call's own deadline.
    fn why(&self) -> Option<&'static str> {
        if self.task.load(Ordering::SeqCst) {
            Some(super::tools::TASK_STOPPED)
        } else if super::stop_generation() != self.generation {
            Some(super::tools::STOPPED)
        } else if super::takeover::taken(self.bundle.get().map(String::as_str), self.takeover) {
            Some(super::takeover::TAKEN_OVER)
        } else if self.dropped.load(Ordering::SeqCst) {
            Some(CANCELLED)
        } else if Instant::now() >= self.deadline {
            Some(OUT_OF_TIME)
        } else {
            None
        }
    }
    fn hit(&self) -> bool {
        self.why().is_some()
    }
    /// Err (not done, with the reason) once the call must not go on (checked after the
    /// approval wait).
    fn check(&self) -> Result<(), Failure> {
        if !super::switches().enabled {
            return Err(Failure::not_done(super::tools::TURNED_OFF));
        }
        self.why().map_or(Ok(()), |why| Err(Failure::not_done(why)))
    }
}

/// `computer-busy` {id, app, agent, busy}: true when an act batch or an app action starts, false
/// when it ends however it ends (this guard's drop, a panic or a dropped call included).
/// Also listed in `computer_status` (`busy_now`) while it lives, for a window that loads
/// after the event.
struct Busy {
    emit: super::Emit,
    app: String,
    agent: String,
    id: u64,
}
/// The running act batches and app actions: (guard id, app, agent, bundle id).
static BUSY: std::sync::Mutex<Vec<(u64, String, String, String)>> = std::sync::Mutex::new(Vec::new());
static BUSY_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `computer_status`'s `busy`: [{id, app, agent}] of the act batches and app actions running
/// now; `id` is the one their `computer-busy` events carry.
pub(super) fn busy_now() -> Vec<Value> {
    BUSY.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(id, app, agent, _)| json!({"id": id, "app": app, "agent": agent})).collect()
}

/// The apps the running batches use, (bundle id, name): what Take over holds.
pub(super) fn busy_bundles() -> Vec<(String, String)> {
    BUSY.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(_, app, _, bundle)| (bundle.clone(), app.clone())).collect()
}

impl Busy {
    fn start(emit: super::Emit, agent: String, app: &str, bundle: &str) -> Self {
        let id = BUSY_ID.fetch_add(1, Ordering::Relaxed);
        BUSY.lock().unwrap_or_else(|p| p.into_inner()).push((id, app.to_string(), agent.clone(), bundle.to_string()));
        let busy = Self { emit, app: app.to_string(), agent, id };
        busy.send(true);
        busy
    }
    /// For `session` in `handle`'s window.
    fn of(handle: &tauri::AppHandle, session: &str, app: &str, bundle: &str) -> Self {
        Self::start(super::emitter(handle), super::cursor::agent_label(handle, session), app, bundle)
    }
    fn send(&self, busy: bool) {
        (self.emit)("computer-busy", json!({"id": self.id, "app": self.app, "agent": self.agent, "busy": busy}));
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|p| p.into_inner()).retain(|(id, ..)| *id != self.id);
        self.send(false);
    }
}

/// Held by a call's future: dropping it (the call finished, timed out or was cancelled)
/// raises the flag its blocking work polls, so a dropped call stops its batch.
#[derive(Default)]
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A running app the user lets this session drive with `scope`. A refusal (policy or the
/// user's) is listed in the activity. An app that is not running is never started here (a
/// snapshot only reads and runs in Plan mode): the agent is told to launch it. `exact`: by
/// bundle id or whole name only (`apps::pick`), as quit needs.
#[allow(clippy::too_many_arguments)]
async fn approved(app: &tauri::AppHandle, session: &str, stop: &Stop, tool: &'static str, scope: Scope, (query, exact): (String, bool), purpose: Option<&str>) -> Result<App, String> {
    let lookup = query.clone();
    let target = native(move || Ok(if exact { mac::apps::find_exact(&lookup) } else { mac::apps::find(&lookup) })).await?.ok_or_else(|| mac::not_running(&query))?;
    permit(app, session, stop, (tool, scope), &target.bundle_id, &target.name, Some(target.pid), purpose).await?;
    Ok(target)
}

#[allow(clippy::too_many_arguments)]
async fn permit(app: &tauri::AppHandle, session: &str, stop: &Stop, (tool, scope): (&'static str, Scope), bundle: &str, name: &str, pid: Option<i32>, purpose: Option<&str>) -> Result<(), String> {
    // A take over ends the call only when it takes this app (`Stop::why`).
    let _ = stop.bundle.set(bundle.to_string());
    // Take over: the user holds the app until Hand back.
    if let Some(why) = super::takeover::held(bundle) {
        activity::record_as(app, session, tool, name, &format!("Not done in {name}: {why}"), Outcome::NotDone);
        return Err(Failure::not_done(why).message);
    }
    if let Err(refused) = allowed_app(name, bundle, pid) {
        activity::record_as(app, session, tool, name, &format!("Blocked {name}: {}", refused.body()), Outcome::Denied);
        return Err(refused.message);
    }
    if let Err(failure) = approval::gate(app, session, bundle, name, purpose, scope, &|| stop.hit(), stop.deadline).await {
        // Turning computer use off closes open prompts: that is a stop, not the user's no.
        let failure = stop.check().err().unwrap_or(failure);
        let summary = if failure.outcome == Outcome::Denied { format!("Denied {name}") } else { format!("Not done in {name}: {}", failure.body()) };
        activity::record_as(app, session, tool, name, &summary, failure.outcome);
        return Err(failure.message);
    }
    // The wait may have outlasted a stop or the switch.
    stop.check().map_err(|f| f.message)
}

/// The app's lease for this session (`lease::take`), then this call's turn among the
/// session's own calls in the app (`lease::exclusive`, waited for until `stop.deadline`); a
/// refusal or a wait that ran out is listed as not done. Both are held until the work ends.
async fn leased(app: &tauri::AppHandle, session: &str, stop: &Stop, tool: &'static str, target: &App) -> Result<(lease::Lease, lease::Exclusive), String> {
    let not_done = |error: &str| activity::record_as(app, session, tool, &target.name, &format!("Not done in {}: {error}", target.name), Outcome::NotDone);
    let held = lease::take(session, &target.bundle_id, &target.name).map_err(|error| {
        not_done(&error);
        Failure::not_done(error).message
    })?;
    let turn = turn(session, stop, target).await.inspect_err(|error| not_done(error.strip_prefix("Not done: ").unwrap_or(error)))?;
    Ok((held, turn))
}

/// This call's turn among the session's own calls in `target` (`lease::exclusive`).
async fn turn(session: &str, stop: &Stop, target: &App) -> Result<lease::Exclusive, String> {
    lease::exclusive(session, &target.bundle_id, &target.name, stop.deadline).await
}

/// Puts the user's app back in front when the target app takes the front by itself
/// (`focus::decide`).
struct FocusGuard<'a> {
    session: &'a str,
    target: App,
    previous: RefCell<Option<App>>,
}
impl<'a> FocusGuard<'a> {
    fn new(session: &'a str, target: App, previous: Option<App>) -> Self {
        Self { session, target, previous: RefCell::new(previous) }
    }
    fn check(&self) -> Option<String> {
        self.check_with(apps::frontmost())
    }
    /// `check` with the front app as read now.
    fn check_with(&self, front: Option<App>) -> Option<String> {
        let previous = self.previous.borrow().clone();
        match focus::decide(previous.as_ref().map(|a| a.pid), front.as_ref().map(|a| a.pid), self.target.pid, apps::user_switching(), focus::restores(self.session)) {
            focus::Move::Keep => None,
            focus::Move::Adopt => {
                *self.previous.borrow_mut() = front;
                None
            }
            focus::Move::Restore => {
                let previous = previous?;
                focus::count_restore(self.session);
                let back = apps::activate(previous.pid).is_ok() && front_again(previous.pid);
                Some(if back {
                    format!("{} came to the front by itself; {} was put back in front", self.target.name, previous.name)
                } else {
                    format!("{} came to the front by itself; {} could not be put back in front", self.target.name, previous.name)
                })
            }
        }
    }
}

/// Activation is asynchronous: whether `pid` is frontmost within 300 ms.
fn front_again(pid: i32) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    loop {
        if apps::frontmost().is_some_and(|front| front.pid == pid) {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The app's window after the policy check (`mac::guard`), whose focused window it reuses.
fn window(app: App, args: &Value) -> Result<mac::Target, Failure> {
    let focused = guard(&app, None)?;
    Ok(mac::target(app, string(args, "window").as_deref(), Some(focused))?)
}

/// `mac::guard`; `front`: the front app as just read (`Front`), else it is looked up.
fn guard(app: &App, front: Option<Option<App>>) -> Result<Option<mac::ax::Element>, Failure> {
    let switches = super::switches();
    if !switches.enabled {
        return Err(Failure::not_done(super::tools::TURNED_OFF));
    }
    mac::guard_with(app, switches.allow_terminals, front)
}

/// The front app read by the focus check after an action, handed to the guard before the
/// next one (or before the read) so one lookup serves both. Not kept when the check put
/// another app in front.
#[derive(Default)]
struct Front(RefCell<Option<Option<App>>>);
impl Front {
    /// `FocusGuard::check` on a front read now, kept for the next `take`.
    fn check(&self, focus: &FocusGuard) -> Option<String> {
        let now = apps::frontmost();
        let note = focus.check_with(now.clone());
        // A note means the focus guard may have moved the front: the next guard looks again.
        *self.0.borrow_mut() = note.is_none().then_some(now);
        note
    }
    fn take(&self) -> Option<Option<App>> {
        self.0.borrow_mut().take()
    }
}

/// When a call of tool `name` must stop working: `arrived` is when the host received it
/// (before the harness's approval), `start` when the handler began. The host's timeout from
/// `start`, less `CALL_MARGIN`, and the whole call's budget from `arrived`
/// (`tools::call_budget`), whichever comes first.
fn call_deadline(name: &str, arrived: Instant, start: Instant) -> Instant {
    let own = start + super::tools::tool_timeout(name).saturating_sub(CALL_MARGIN);
    own.min(start + super::tools::call_budget(start.saturating_duration_since(arrived)))
}

/// `generation`: the stop generation the call's host was made under, checked when the call
/// arrived. `arrived`: when the host received the call (`tools::arrival`).
pub async fn dispatch(app: tauri::AppHandle, session: String, stopped: Arc<AtomicBool>, generation: u64, arrived: Instant, name: String, args: Value) -> Result<Value, String> {
    let cancel = Cancel::default();
    let stop = Stop { task: stopped, dropped: cancel.0.clone(), generation, takeover: super::takeover::generation(), bundle: Default::default(), deadline: call_deadline(&name, arrived, Instant::now()) };
    let (tool, action, handle) = (name.clone(), string(&args, "action"), app.clone());
    // The act and snapshot paths check page walls (refs inside a walled page): the kept list
    // while the channels are unchanged, so normally no store lock. Unreadable walls refuse
    // apps that may show a web page (`walls_known`).
    let walls = native(move || {
        let walls = matches!(tool.as_str(), "pandacode_computer_act" | "pandacode_computer_snapshot").then(|| refresh_walls(&handle).err()).flatten();
        present(&tool, action.as_deref()).map_err(|f| f.message)?;
        Ok(walls)
    })
    .await?;
    // The agent's stated purpose, shown in an approval prompt as its words.
    let purpose = approval::purpose(args["purpose"].as_str());
    let walls_for = |target: &App| walls_known(walls.as_ref(), mac::may_show_web(&target.bundle_id, Some(target.pid)));
    let result = match name.as_str() {
        "pandacode_computer_status" => native(status).await,
        "pandacode_computer_snapshot" => {
            let target = approved(&app, &session, &stop, "snapshot", Scope::View, (string(&args, "app").unwrap_or_default(), false), purpose.as_deref()).await?;
            walls_for(&target).map_err(|f| f.message)?;
            // Not while another call of this task acts in the app: its read and the act's
            // settle would race for the refs and the baseline the next diff compares against.
            let held = turn(&session, &stop, &target).await?;
            let handle = app.clone();
            native(move || {
                let _held = held;
                snapshot(&handle, &session, &stop, target, &args)
            })
            .await
        }
        "pandacode_computer_act" => {
            let target = approved(&app, &session, &stop, "act", Scope::Act, (string(&args, "app").unwrap_or_default(), false), purpose.as_deref()).await?;
            if let Err(failure) = walls_for(&target) {
                activity::record_as(&app, &session, "act", &target.name, &format!("Not done in {}: {}", target.name, failure.body()), failure.outcome);
                return Err(failure.message);
            }
            let held = leased(&app, &session, &stop, "act", &target).await?;
            // The lease and the turn move into the blocking work: held until the batch really
            // ends, even when the host drops this call first.
            native(move || {
                let _held = held;
                run_act(&app, &session, &stop, target, &args)
            })
            .await
        }
        "pandacode_computer_app" => app::manage(&app, &session, &stop, &args).await,
        "pandacode_computer_handoff" => {
            // The app as the window and the log show it: the agent's words, cleaned.
            let (target, reason) = (string(&args, "app").and_then(|name| super::shown_text(&name, approval::MAX_APP_NAME)), string(&args, "reason").unwrap_or_default());
            let wait = handoff::TIMEOUT.min(stop.deadline.saturating_duration_since(Instant::now()));
            let outcome = handoff::request(&app, &session, target.clone(), reason.clone(), &|| stop.hit(), wait).await?;
            let (outcome_kind, summary) = if outcome == approval::Outcome::Answer(true) { (Outcome::Ok, "Handoff done") } else { (Outcome::NotDone, "Handoff not done") };
            activity::record_as(&app, &session, "handoff", target.as_deref().unwrap_or(""), &handoff_summary(summary, &reason), outcome_kind);
            Ok(json!(handoff_told(outcome, stop.why(), wait)))
        }
        _ => Err("Unknown PandaCode tool.".into()),
    };
    drop(cancel);
    result
}

/// Reads the bot chat's tunnel hosts for the page wall (`policy::own_served`) from
/// `web::public_urls`, which reuses its list while the channels are unchanged. Err when they
/// could not be read: the walls are unknown, and `walls_known` refuses.
fn refresh_walls(app: &tauri::AppHandle) -> Result<(), Failure> {
    match crate::bots::channels::web::public_urls(app) {
        Ok(urls) => {
            policy::set_public_hosts(&urls);
            Ok(())
        }
        Err(error) => {
            eprintln!("Computer use: could not read the web chat's public URLs: {error}");
            Err(Failure::not_done(WALLS_UNKNOWN))
        }
    }
}
const WALLS_UNKNOWN: &str = "Could not read the web chat's addresses, so this app's web pages can't be checked; nothing was done. Try again.";

/// The refusal (`refresh_walls`'s) when the walls could not be read and the app may show a
/// web page (`mac::may_show_web`): unknown walls refuse.
fn walls_known(unread: Option<&Failure>, shows_web: bool) -> Result<(), Failure> {
    match unread {
        Some(failure) if shows_web => Err(failure.clone()),
        _ => Ok(()),
    }
}

/// The handoff's activity line: the reason is the agent's words, quoted so the log redacts it.
fn handoff_summary(summary: &str, reason: &str) -> String {
    format!("{summary}: {}", activity::quoted(&super::shown_text(reason, handoff::MAX_REASON).unwrap_or_default()))
}

/// What a handoff's agent is told. A wait that stopped says why (`Stop::why`): the call's
/// own deadline is a timeout the agent may wait again after, a dropped call is cancelled;
/// only the user's stops (and turning computer use off) read as the user stopping.
fn handoff_told(outcome: approval::Outcome<bool>, why: Option<&str>, wait: std::time::Duration) -> String {
    match (outcome, why) {
        (approval::Outcome::Stopped, Some(OUT_OF_TIME)) => handoff::result(approval::Outcome::TimedOut, wait),
        (approval::Outcome::Stopped, Some(CANCELLED)) => Failure::not_done(CANCELLED).message,
        (approval::Outcome::Stopped, Some(super::takeover::TAKEN_OVER)) => Failure::not_done(super::takeover::TAKEN_OVER).message,
        (outcome, _) => handoff::result(outcome, wait),
    }
}

fn status() -> Result<Value, String> {
    let status = super::status();
    // The front app and a count: `pandacode_computer_app list` names the rest.
    let running = mac::apps::list().into_iter().filter(app::listable).count();
    Ok(json!({
        "accessibility": status.accessibility,
        "screenRecording": status.screen_recording,
        "frontmost": mac::apps::frontmost().filter(app::listable).map(|a| json!({"name": a.name, "bundleId": a.bundle_id})),
        "runningApps": running,
        "stop": super::STOP_HINT,
        "note": "Act in the background: prefer refs from pandacode_computer_snapshot. pandacode_computer_app list names the running apps.",
    }))
}

fn snapshot(handle: &tauri::AppHandle, session: &str, stop: &Stop, app: App, args: &Value) -> Result<Value, String> {
    let target = window(app, args).map_err(|f| f.message)?;
    let mode = string(args, "mode").unwrap_or_else(|| "tree".into());
    let max = args["maxNodes"].as_u64().map_or(DEFAULT_NODES, |n| (n as usize).clamp(20, MAX_NODES));
    let mut text = mac::header(&target);
    let mut read = None;
    if mode != "screenshot" {
        let query = string(args, "query");
        let roles: Vec<String> = args["roles"].as_array().map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        let root = match string(args, "root") {
            Some(reference) => Some(root_element(session, &target, &reference)?),
            None => None,
        };
        let filter = mac::Filter { query: query.as_deref(), roles: &roles, offset: args["offset"].as_u64().map_or(0, |n| n.min(MAX_OFFSET) as usize), scoped: false };
        let narrow = mac::Narrow { filter, root, offscreen: args["includeOffscreen"].as_bool() == Some(true), ..Default::default() };
        let done = mac::read(session, &target, Some(max), true, &narrow, &|| stop.hit(), None);
        // Actions are read only for the lines this result sends (`tree::Show`), within
        // `ACTIONS_TIME`; a call the app did not answer ends them (`tree::ActionBudget`).
        let until = Instant::now() + ACTIONS_TIME;
        let names = |id: u32| {
            let asked = Instant::now();
            let names = mac::action_names(session, &target.app.bundle_id, id);
            (asked.elapsed() < UNANSWERED).then_some(names)
        };
        let over = || stop.hit() || Instant::now() >= until;
        let budget = super::tree::ActionBudget::new(&names, &over);
        let actions = |id: u32| budget.get(id);
        let show = super::tree::Show { frames: args["frames"].as_bool() == Some(true), actions: (args["actions"].as_bool() == Some(true)).then_some(&actions as &dyn Fn(u32) -> String) };
        text += &mac::read_text(&done, args["full"].as_bool() == Some(true), show);
        text += &budget.note().unwrap_or_default();
        read = Some(done);
    }
    if mode == "tree" {
        return Ok(json!(text));
    }
    let region = region(args)?;
    checked_screenshot(handle, &target, stop, read.as_ref(), region, None).map(|(jpeg, note)| mac::image_result(&jpeg, &text, &note)).map_err(|f| f.message)
}

/// The screenshot `region` argument: {x, y, w, h} in window points, or None.
fn region(args: &Value) -> Result<Option<[f64; 4]>, String> {
    let region = &args["region"];
    if region.is_null() {
        return Ok(None);
    }
    let get = |key: &str| region[key].as_f64().ok_or_else(|| "region is {x, y, w, h} in window points.".to_string());
    Ok(Some([get("x")?, get("y")?, get("w")?, get("h")?]))
}

/// A screenshot of `target` (or `region` of it) behind the page walls (`walled`), checked
/// again after the capture: a page that changed (or became walled) meanwhile discards the
/// image. A stop is not done. `kept`: the session whose last whole read's web areas stand
/// for the window (`walled`), when the read after an act was skipped as unchanged.
fn checked_screenshot(app: &tauri::AppHandle, target: &mac::Target, stop: &Stop, read: Option<&mac::Read>, region: Option<[f64; 4]>, kept: Option<&str>) -> Result<(Vec<u8>, String), Failure> {
    walls_known(refresh_walls(app).err().as_ref(), mac::may_show_web(&target.app.bundle_id, Some(target.app.pid)))?;
    let (before, areas) = walled(target, stop, read, kept)?;
    let unidentified = Failure::not_done(mac::capture::UNIDENTIFIED);
    let shot = mac::screenshot(target, region, &|| stop.hit()).map_err(|error| match stop.why() {
        Some(why) => Failure::not_done(why),
        None if error == unidentified.message => unidentified,
        None => Failure::from(error),
    })?;
    let after = after_check(areas.as_ref(), |areas| mac::recheck_web_areas(target, areas, &|| stop.hit()), || mac::web_area_urls(target, &|| stop.hit(), read));
    if let Some(changed) = changed_meanwhile(&target.app.name, &before, after) {
        return Err(stop.why().map_or(changed, Failure::not_done));
    }
    Ok(shot)
}

/// The check after the capture: the web areas the first check found, their URLs read again
/// (`again`: `mac::recheck_web_areas`, which fails closed), or the whole check again
/// (`full`) when it handed back none.
fn after_check<A, R>(found: Option<&A>, again: impl FnOnce(&A) -> R, full: impl FnOnce() -> R) -> R {
    found.map_or_else(full, again)
}

/// The refusal when the window's pages changed between the wall check (`before`) and the
/// capture (`after`: the URLs read again, and whether all were): a new, gone or walled page,
/// or a re-check that could not finish.
fn changed_meanwhile(name: &str, before: &[String], (mut after, complete): (Vec<String>, bool)) -> Option<Failure> {
    let mut before = before.to_vec();
    before.sort();
    after.sort();
    (!complete || after != before || !policy::screenshot_allowed(&after, true)).then(|| Failure::refused(format!("{name}'s page changed while the screenshot was taken, so it was discarded. Take it again.")))
}

/// The refusal of a screenshot of a window that shows a walled page (`policy::extension_url`)
/// anywhere, or whose web areas could not all be checked (`policy::screenshot_allowed`): the
/// image would show what the tree leaves out. A check the call's stop cut short is not done.
/// `read`: this call's read of the window, whose web areas are reused when it was whole;
/// `kept` (`checked_screenshot`): the session whose kept web areas of this window are checked
/// again instead of walking it (`wall_route`).
/// Ok: the URLs checked, for `changed_meanwhile`, and the web areas found (`after_check`).
fn walled(target: &mac::Target, stop: &Stop, read: Option<&mac::Read>, kept: Option<&str>) -> Result<(Vec<String>, Option<mac::WebAreas>), Failure> {
    let kept = kept.and_then(|session| mac::kept_web_areas(session, &target.app.bundle_id, &target.window));
    let (urls, complete, areas) = wall_route(kept, |areas| mac::recheck_web_areas(target, areas, &|| stop.hit()), || mac::web_area_check(target, &|| stop.hit(), read));
    if policy::screenshot_allowed(&urls, complete) {
        return Ok((urls, areas));
    }
    let name = &target.app.name;
    if urls.iter().any(|url| policy::extension_url(url)) {
        return Err(Failure::refused(format!("{name} shows a password, extension, browser or PandaCode page (settings, about:, DevTools, the bot web chat), so no screenshot.")));
    }
    if let Some(why) = stop.why() {
        return Err(Failure::not_done(why));
    }
    Err(Failure::refused(format!("{name}'s window could not be fully checked for password or extension pages (too big, or slow to answer), so no screenshot. Use the tree, or try a smaller window.")))
}

/// The wall check's web areas: `kept` ones (the last whole read's, after a read skipped as
/// unchanged) re-checked with `again` (`mac::recheck_web_areas`: URLs and the engine search,
/// failing closed); otherwise, or when that re-check is incomplete, the `full` check.
fn wall_route<A>(kept: Option<A>, again: impl FnOnce(&A) -> (Vec<String>, bool), full: impl FnOnce() -> (Vec<String>, bool, Option<A>)) -> (Vec<String>, bool, Option<A>) {
    if let Some(kept) = kept {
        let (urls, complete) = again(&kept);
        if complete {
            return (urls, true, Some(kept));
        }
    }
    full()
}

/// The most time a snapshot's `actions: true` spends reading action names.
const ACTIONS_TIME: std::time::Duration = std::time::Duration::from_millis(400);
/// An action-name read this slow hit its 0.25 s timeout: the app is not answering.
const UNANSWERED: std::time::Duration = std::time::Duration::from_millis(200);

/// The furthest a snapshot may page (`offset`).
const MAX_OFFSET: u64 = 20_000;

/// The element behind a snapshot's `root` ref: the target app's own, outside any browser
/// extension page.
fn root_element(session: &str, target: &mac::Target, reference: &str) -> Result<mac::ax::Element, String> {
    let element = mac::element(session, &target.app.bundle_id, reference)?;
    if element.pid() != Some(target.app.pid) {
        return Err(format!("{reference} does not belong to {}; take a new snapshot.", target.app.name));
    }
    if mac::in_walled_page(session, &target.app.bundle_id, &element) {
        return Err(Failure::refused(policy::EXTENSION_REFUSAL).message);
    }
    Ok(element)
}

const HOVER_NOTE: &str = "The hover changed nothing in the tree; hover-only UI may not show to Accessibility. Click the hover target if you need it.\n";

fn run_act(app: &tauri::AppHandle, session: &str, stop: &Stop, target_app: App, args: &Value) -> Result<Value, String> {
    let name = target_app.name.clone();
    let ready = super::actions::parse(&args["actions"]).map_err(Failure::from).and_then(|actions| window(target_app, args).map(|target| (actions, target)));
    let (actions, target) = match ready {
        Ok(ready) => ready,
        Err(error) => {
            activity::record_as(app, session, "act", &name, &format!("Could not act in {name}: {}", error.message), error.outcome);
            return Err(error.message);
        }
    };
    // Only a batch that is ready to run shows the busy chip.
    let _busy = Busy::of(app, session, &target.app.name, &target.app.bundle_id);
    let cancelled = || stop.hit();
    let why = || stop.why();
    // The run draws the agent cursor only where the user can see the target window.
    let point = |x: f64, y: f64| super::agent_point(app, session, &stop.task, x, y);
    // A lock mid-batch (or during the approval prompt) stops the rest.
    let front = Front::default();
    let check = || guard(&target.app, front.take()).and_then(|_| present("pandacode_computer_act", None));
    let focus = FocusGuard::new(session, target.app.clone(), apps::frontmost());
    let after = || front.check(&focus);
    let step = after_batch(args);
    // The fingerprint before the batch: what the read after it may compare against to skip
    // itself (`unchanged`), and the settle wait's first fingerprint. Not taken when the batch
    // surely posts synthetic input to a web engine, which is never skipped.
    let web_synthetic = mac::may_show_web(&target.app.bundle_id, Some(target.app.pid)) && actions.iter().any(surely_synthetic);
    let print = (step != AfterBatch::Skip && !web_synthetic).then(|| mac::ax::fingerprint(target.app.pid, &target.window));
    let run = act::Run { session, target: &target, stopped: &why, guard: &check, point: &point, after: &after, windows: Default::default() };
    let started = Instant::now();
    let (done, failure) = run.all(&actions);
    let batch = Batch { synthetic: mac::input::posted_since(started), web: mac::may_show_web(&target.app.bundle_id, Some(target.app.pid)) };
    if cancelled() {
        super::cursor::hide();
    }
    let summary = activity::describe(&actions, done.len(), failure.as_ref().map(|(i, e)| (*i, e.message.as_str())), &target.app.name);
    activity::record_as(app, session, "act", &target.app.name, &summary, failure.as_ref().map_or(Outcome::Ok, |(_, e)| e.outcome));
    let mut text = reports(&actions, &done, failure.as_ref())?;
    // The agent asked for the reports only: no settle wait, no read.
    if step == AfterBatch::Skip {
        return Ok(json!(text));
    }
    let focused = match guard(&target.app, front.take()) {
        Ok(focused) => focused,
        // The outcome prefix stays first: the reports of what ran follow.
        Err(error) => return Err(format!("{}\n{text}", error.prefixed("Stopped before reading the result: ").message)),
    };
    // The batch's window list is still current only when its last action opened nothing.
    let shown = run.shown();
    // A dialog or new window may have taken focus: read the window the app shows now.
    let after = mac::retarget(target, string(args, "window").as_deref(), focused);
    let read = settled(session, &after, &cancelled, shown.as_deref(), print, batch);
    let tree = read.as_ref().map_or_else(|| NO_CHANGES.to_string(), |read| mac::read_text(read, false, super::tree::Show { frames: args["frames"].as_bool() == Some(true), actions: None }));
    text += &mac::header(&after);
    if actions.iter().any(|a| matches!(a, super::actions::Action::Hover { .. })) && tree.ends_with("No changes.\n") {
        text += HOVER_NOTE;
    }
    text += &tree;
    if step == AfterBatch::ReadAndScreenshot {
        // The actions ran: a refused or stopped screenshot is a note after their result, not
        // an error; a real capture failure still is.
        let kept = read.is_none().then_some(session);
        return match checked_screenshot(app, &after, stop, read.as_ref(), None, kept) {
            Ok((jpeg, note)) => Ok(mac::image_result(&jpeg, &text, &note)),
            Err(failure) if failure.outcome == Outcome::Failed && stop.why().is_none() => Err(failure.message),
            Err(failure) => Ok(json!(format!("{text}{}\n", failure.message))),
        };
    }
    Ok(json!(text))
}

/// What follows an act batch: nothing (`snapshot: false`: the reports only, no settle wait,
/// no read), the settled read, or the read and a screenshot.
#[derive(Debug, PartialEq, Eq)]
enum AfterBatch {
    Skip,
    Read,
    ReadAndScreenshot,
}
fn after_batch(args: &Value) -> AfterBatch {
    match (args["snapshot"].as_bool(), args["screenshot"].as_bool()) {
        (Some(false), _) => AfterBatch::Skip,
        (_, Some(true)) => AfterBatch::ReadAndScreenshot,
        _ => AfterBatch::Read,
    }
}

/// The batch's reports, numbered. A step that was denied, refused or not done makes the call
/// an error with that outcome prefix first, so it never reads as done; then which step did
/// not run and the reports of those before it. A real failure is reported after the steps
/// that ran, and the tree still follows.
fn reports(actions: &[Action], done: &[String], failure: Option<&(usize, Failure)>) -> Result<String, String> {
    let ran = done.iter().enumerate().map(|(i, report)| format!("{i}. {report}\n")).collect::<String>();
    match failure {
        None => Ok(ran),
        Some((index, error)) if error.outcome == Outcome::Failed => Ok(format!("{ran}Action {index} failed: {}\nActions after it did not run.\n", error.message)),
        Some((index, error)) => {
            let kind = actions.get(*index).map_or("action", Action::kind);
            let before = if ran.is_empty() { "No action ran before it.\n".to_string() } else { format!("Actions before it:\n{ran}") };
            Err(format!("{}\nAction {index} ({kind}) did not run. {before}", error.message))
        }
    }
}

/// What a skipped read reports: what `read_text` says for a diff with nothing in it.
const NO_CHANGES: &str = "Changes since the last read:\nNo changes.\n";

/// The window once it stops changing (`act::settle`: a cheap fingerprint polled until it
/// holds still, then one read: the notified subtrees merged into the baseline when that
/// works, else a full read); its tree becomes the baseline of the next diff, so what
/// is reported is exactly what the next act diffs against. Read with the default line cap.
/// None: nothing changed (`unchanged`, against `before`, the fingerprint taken before the
/// batch), so the read was skipped and the baseline stays.
fn settled(session: &str, target: &mac::Target, cancelled: &dyn Fn() -> bool, shown: Option<&[mac::capture::Shown]>, before: Option<mac::ax::Fingerprint>, batch: Batch) -> Option<mac::Read> {
    let (pid, bundle) = (target.app.pid, &target.app.bundle_id);
    let print = || mac::ax::fingerprint(pid, &target.window);
    // The settle wait's fingerprints start from the one before the batch (`settle_after`).
    let read = act::settle_after(pid, batch.sync_ax(), cancelled, print, before.clone(), || {
        let same = || before.as_ref().is_some_and(|before| *before == print());
        if unchanged(mac::settle::since_arm(pid), mac::baseline_window(session, bundle).as_ref(), &target.window, batch.may_skip(), same) {
            SETTLE_READS[SKIPPED].fetch_add(1, Ordering::Relaxed);
            return None;
        }
        // Few known elements changed: only they are read again (`baseline::merged_read`),
        // else the whole window; both within one read's time.
        let merge = |deadline| mac::settle::notified(pid).and_then(|notified| mac::baseline::merged_read(session, target, &notified, cancelled, deadline));
        let full = |deadline| mac::read(session, target, None, false, &mac::Narrow { deadline: Some(deadline), ..Default::default() }, cancelled, shown);
        Some(merge_or_read(merge, full))
    })?;
    // Kept even when its deadline cut it (marked partial): the next diff then compares only
    // the nodes both reads saw, instead of reporting this batch's changes again.
    mac::remember(session, bundle, &read);
    Some(read)
}

/// What a batch was, for the settle after it: whether it posted synthetic input (else it ran
/// Accessibility actions only) and whether the app may be a web engine (`mac::may_show_web`),
/// whose notifications come late.
#[derive(Clone, Copy)]
struct Batch {
    synthetic: bool,
    web: bool,
}
impl Batch {
    /// Synchronous Accessibility actions in an app that is no web engine: silence soon means
    /// nothing changed (`settle::EARLY`).
    fn sync_ax(self) -> bool {
        !self.synthetic && !self.web
    }
    /// The read may be skipped as unchanged: never after synthetic input to a web engine.
    fn may_skip(self) -> bool {
        !(self.synthetic && self.web)
    }
}

/// Whether the read after a batch is skipped: it `may_skip` (`Batch`), the observer armed
/// for the batch saw no notification at all through it and its settle (`notified`: None when
/// it could not tell), there is a whole baseline of this `window` to report "No changes."
/// against (`baseline`: its window; another window's or none never is), and the
/// cheap fingerprint (`same_print`, asked last) is the one from before the batch.
fn unchanged<W: PartialEq>(notified: Option<usize>, baseline: Option<&W>, window: &W, may_skip: bool, same_print: impl FnOnce() -> bool) -> bool {
    may_skip && notified == Some(0) && baseline == Some(window) && same_print()
}

/// The read after a batch: the `merge` of what changed into the baseline (its subtree reads
/// stop at `baseline::SUBTREE_TIME`), else the `full` read with a whole read's time of its
/// own from when it starts, so a failed merge never leaves a big window cut short.
fn merge_or_read<R>(merge: impl FnOnce(Instant) -> Option<R>, full: impl FnOnce(Instant) -> R) -> R {
    let read = merge(Instant::now() + mac::DEADLINE).inspect(|_| {
        SETTLE_READS[MERGED].fetch_add(1, Ordering::Relaxed);
    });
    read.unwrap_or_else(|| {
        SETTLE_READS[FULL].fetch_add(1, Ordering::Relaxed);
        full(Instant::now() + mac::DEADLINE)
    })
}

/// Settle reads since launch by kind (`SKIPPED`, `MERGED`, `FULL`), for the live benchmark.
static SETTLE_READS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
const SKIPPED: usize = 0;
const MERGED: usize = 1;
const FULL: usize = 2;

/// Whether `action` always posts synthetic input (no Accessibility path): keys, pointer
/// moves, drags, scrolls and coordinate or modified clicks. A guess either way costs only
/// speed: the read after the batch still goes by what was posted (`Batch`).
fn surely_synthetic(action: &Action) -> bool {
    match action {
        Action::Key { .. } | Action::Hover { .. } | Action::Drag { .. } | Action::Scroll { .. } | Action::Hold { .. } | Action::MouseDown { .. } | Action::MouseUp { .. } => true,
        Action::Click { reference, modifiers, .. } => reference.is_none() || !modifiers.is_empty(),
        _ => false,
    }
}

mod app;
#[cfg(test)]
mod tests;
