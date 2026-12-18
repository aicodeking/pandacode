//! Bambooed PandaDive: a vision agent on the user's Bambooed monthly PandaDive allowance that
//! drives a Mac app by sight. Each step screenshots the app's window, asks
//! `POST /v1/pandadive/step` for the next actions (0..1 fractions of the screenshot) and runs
//! them as ordinary computer calls ([`crate::computer::tools::Call::run`]), so per-app approval,
//! leases, refused apps, page walls, Stop, Take over and the activity log apply unchanged.
//!
//! Offered two ways (docs/bambooed.md): the agent tool `pandacode_pandadive_run`, listed with the
//! computer tools while Bambooed is connected, and the Local harness's `pandadive` and
//! `pandadive-fast` models, whose turns run the same loop on the user's message ([`turn`]).
use crate::computer::tools::Call;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::Emitter;

mod api;
mod turn;
mod wire;
#[cfg(test)]
mod tests;

pub(crate) use api::Quota;
pub(crate) use turn::{models, turn, is_model};

pub(crate) const TOOL: &str = "pandacode_pandadive_run";
/// Settings hears each step's quota on this event, so its card stays live without polling.
const QUOTA_EVENT: &str = "pandadive-quota";
const MAX_GOAL: u64 = 4000;
/// The gateway cuts history lines at 160 characters: a short thought keeps the action and its outcome.
const THOUGHT_CHARS: usize = 100;
/// `tools` is on for the server's web search, whose prompt also offers tools PandaCode never runs.
const TOOLS_NOTE: &str = "0. Note: only screen actions and web_search work here. Shell, AppleScript and file tools are not available.";
/// PandaDive's own per-task step cap for Standard; Super Fast's comes from the quota.
const STANDARD_STEPS: u32 = 75;
const FAST_STEPS: u32 = 100;
/// A call stops starting steps when less than this is left of its 290 s budget, so the step in
/// flight (the gateway and the act) still answers in time; the agent then calls again.
const RESERVE: Duration = Duration::from_secs(70);
const STEPS_PER_CALL: u32 = 25;
const STEP_TIMEOUT: Duration = Duration::from_secs(90);
const RETRY_WAIT: Duration = Duration::from_secs(2);
/// Kept free after a step's request for its act (up to a minute of waits ends early at the
/// call's deadline, which pauses the run).
const ACT_ROOM: Duration = Duration::from_secs(15);
/// A request with less time than this is not started; the run pauses instead.
const MIN_STEP: Duration = Duration::from_secs(20);
const HISTORY_KEEP: usize = 16;
const HISTORY_SEND: usize = 12;
/// A short settle after each batch, before the next screenshot.
const SETTLE_MS: u64 = 400;
const NOT_CONNECTED: &str = "Bambooed is not connected. Connect it in Settings → Agents → Providers.";
const NO_SCREENSHOTS: &str = "PandaDive works from screenshots, which are turned off in Settings → Tools → Computer use.";

pub(crate) fn spec() -> Value {
    crate::agent_tools::spec("pandadive_run", "Hand an app task to Bambooed PandaDive, a vision agent on the user's monthly PandaDive steps: it screenshots app's window and clicks, types, drags and scrolls until goal is done. Good for testing an app by sight. Same per-app approval as computer_act. Returns status (done, answer, failed, stuck, continue: call again with the same goal), text and steps.",
        json!({"app":{"type":"string"},"goal":{"type":"string","maxLength":MAX_GOAL},"window":{"type":"string"},"mode":{"type":"string","enum":["standard","fast"]},"maxSteps":{"type":"integer","minimum":1,"maximum":200}}), &["app", "goal"])
}

tokio::task_local! {
    /// The picker turn's per-step progress line (`turn`); tool calls from a harness have none.
    static PROGRESS: Arc<dyn Fn(&str) + Send + Sync>;
}

fn progress(line: &str) {
    let _ = PROGRESS.try_with(|report| report(line));
}

/// A run kept between calls of the same task, app, goal and mode ("continue").
struct Dive {
    /// The app the call named: a kept run resumes only for the same one.
    requested: String,
    /// The app driven now (`open_app` moves it).
    app: String,
    goal: String,
    /// The caller's `maxSteps`, never past the mode's cap.
    asked_steps: Option<u32>,
    kept_at: Instant,
    fast: bool,
    window: Option<String>,
    history: Vec<String>,
    steps: u32,
    max_steps: u32,
    prior: Option<String>,
    tool_output: Option<Value>,
    repeats: wire::Repeats,
    session_id: String,
    quota: Option<Quota>,
}

/// The paused run of each task. ponytail: one per task; a second concurrent call in the same
/// task starts its own run and the later pause wins.
static DIVES: Mutex<Option<HashMap<String, Dive>>> = Mutex::new(None);
/// A paused run older than this starts over: its history no longer matches the screen.
const KEPT_FOR: Duration = Duration::from_secs(15 * 60);

fn take_dive(session: &str, app: &str, goal: &str, fast: bool) -> Option<Dive> {
    let mut dives = DIVES.lock().unwrap_or_else(|p| p.into_inner());
    let dive = dives.get_or_insert_with(HashMap::new).remove(session)?;
    (dive.requested == app && dive.goal == goal && dive.fast == fast && dive.kept_at.elapsed() < KEPT_FOR).then_some(dive)
}

fn keep_dive(session: &str, mut dive: Dive) {
    dive.kept_at = Instant::now();
    DIVES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(session.to_owned(), dive);
}

/// The validated arguments of a call.
#[derive(Debug, PartialEq)]
pub(crate) struct Request {
    pub app: String,
    pub goal: String,
    pub window: Option<String>,
    pub fast: bool,
    pub max_steps: Option<u32>,
}

pub(crate) fn parse(args: &Value) -> Result<Request, String> {
    let mut args = args.clone();
    crate::agent_tools::drop_nulls(&mut args);
    crate::agent_tools::validate_spec(&[spec()], TOOL, &args)?;
    let mut target = json!({"app": args["app"]});
    if let Some(window) = args.get("window") {
        target["window"] = window.clone();
    }
    crate::computer::tools::validate("pandacode_computer_snapshot", &target)?;
    let text = |key: &str| args[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    Ok(Request {
        app: text("app").ok_or("Give app: the app to drive.")?,
        goal: text("goal").ok_or("Give goal: what PandaDive should do or find out.")?,
        window: text("window"),
        fast: args["mode"] == "fast",
        max_steps: args["maxSteps"].as_u64().map(|n| n.clamp(1, 200) as u32),
    })
}

/// `pandacode_pandadive_run`.
pub(crate) async fn run_tool(call: &Call, args: Value) -> Result<Value, String> {
    let request = parse(&args)?;
    let settings = call.refused()?;
    if !settings.allow_screenshots {
        return Err(NO_SCREENSHOTS.into());
    }
    let key = crate::bambooed::key().ok_or(NOT_CONNECTED)?;
    let base = crate::bambooed::base_url()?;
    let dive = take_dive(&call.session, &request.app, &request.goal, request.fast).unwrap_or_else(|| Dive {
        requested: request.app.clone(),
        app: request.app.clone(),
        goal: request.goal.clone(),
        asked_steps: request.max_steps,
        kept_at: Instant::now(),
        fast: request.fast,
        window: request.window.clone(),
        history: Vec::new(),
        steps: 0,
        max_steps: step_cap(request.max_steps, if request.fast { FAST_STEPS } else { STANDARD_STEPS }),
        prior: None,
        tool_output: None,
        repeats: wire::Repeats::default(),
        session_id: uuid::Uuid::new_v4().simple().to_string(),
        quota: None,
    });
    dive_loop(call, &base, &key, dive).await
}

/// The caller's `maxSteps`, never past the mode's per-task cap.
fn step_cap(asked: Option<u32>, cap: u32) -> u32 {
    asked.unwrap_or(cap).min(cap)
}

/// How a run ended, for the agent.
fn finished(status: &str, text: &str, dive: &Dive) -> Value {
    let mut result = json!({"status": status, "text": text, "steps": dive.steps});
    if let Some(quota) = &dive.quota {
        result["quota"] = json!(quota.summary(dive.fast));
    }
    if status == "continue" {
        result["next"] = json!("Call pandacode_pandadive_run again with the same app and goal to go on from here.");
    }
    result
}

/// The user's stops and denials end a run; anything else is reported to the model and it goes on.
/// A call that ran out of its own time is no stop: the next turn of the loop pauses the run.
fn fatal(error: &str) -> bool {
    (error.starts_with("Not done") && !error.contains(OUT_OF_TIME)) || error.starts_with("Denied")
}
/// `computer::run::OUT_OF_TIME`'s opening words (that module is macOS-only).
const OUT_OF_TIME: &str = "Ran out of time for this call";

/// What is left of the call's 290 s budget.
fn left(call: &Call) -> Duration {
    crate::computer::tools::CALL_BUDGET.saturating_sub(call.arrived.elapsed())
}

/// Pauses the run for the next call ("continue").
fn pause(call: &Call, dive: Dive) -> Result<Value, String> {
    let result = finished("continue", &format!("Paused after {} steps to stay inside one tool call.", dive.steps), &dive);
    keep_dive(&call.session, dive);
    Ok(result)
}

/// `work`, ended early by the user's stops (`Call::refused`), polled while a request is out.
async fn stoppable<T>(call: &Call, work: impl std::future::Future<Output = T>) -> Result<T, String> {
    tokio::select! {
        done = work => Ok(done),
        stopped = async {
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Err(error) = call.refused() {
                    return error;
                }
            }
        } => Err(stopped),
    }
}

async fn dive_loop(call: &Call, base: &str, key: &str, mut dive: Dive) -> Result<Value, String> {
    for this_call in 0.. {
        call.refused()?;
        if dive.steps >= dive.max_steps {
            return Ok(finished("stuck", &format!("Stopped after {} steps without finishing.", dive.steps), &dive));
        }
        if this_call >= STEPS_PER_CALL || left(call) < RESERVE {
            return pause(call, dive);
        }
        let shot = match snapshot(call, &dive).await {
            Ok(shot) => shot,
            Err(error) => {
                // A missing window or an approval that ran out the time keeps the run and its step count.
                keep_dive(&call.session, dive);
                return Err(error);
            }
        };
        // The snapshot may have waited on an approval: the gateway gets what is left, less room
        // for the act.
        let timeout = left(call).saturating_sub(ACT_ROOM).min(STEP_TIMEOUT);
        if timeout < MIN_STEP {
            return pause(call, dive);
        }
        let reply = match stoppable(call, step(&|| left(call), base, key, &dive, &shot, timeout)).await? {
            Ok(reply) => reply,
            Err(api::StepError::Limit(message) | api::StepError::Fatal(message)) => return Err(format!("{message} (PandaDive stopped after {} steps.)", dive.steps)),
            Err(error) => {
                // A failed request keeps the run, so calling again goes on from here.
                let message = format!("{} Call again with the same app and goal to go on.", error.message());
                keep_dive(&call.session, dive);
                return Err(message);
            }
        };
        if let Some(quota) = Quota::read(&reply["quota"]) {
            let _ = call.app.emit(QUOTA_EVENT, &quota);
            if dive.fast && quota.fast.max_steps_per_task > 0 {
                dive.max_steps = step_cap(dive.asked_steps, quota.fast.max_steps_per_task.min(u64::from(u32::MAX)) as u32);
            }
            dive.quota = Some(quota);
        }
        dive.steps += 1;
        dive.tool_output = None;
        let thought = crate::bambooed::clean(reply["thought"].as_str().unwrap_or_default(), THOUGHT_CHARS);
        let label = wire::label(&reply);
        progress(&format!("Step {}: {thought} → {label}", dive.steps));
        crate::computer::activity::record_as(&call.app, &call.session, "pandadive", &shot.window.name, &format!("PandaDive step {}: {label}", dive.steps), crate::computer::activity::Outcome::Ok);
        let outcome = match wire::plan(&reply, &shot.window, !dive.fast) {
            wire::Plan::Answer(text) => return Ok(finished("answer", &text, &dive)),
            wire::Plan::Done { success, text } => return Ok(finished(if success { "done" } else { "failed" }, &text, &dive)),
            plan => perform(call, &mut dive, &shot.window, plan).await?,
        };
        dive.history.push(format!("{}. {thought} → {label}{outcome}", dive.steps));
        let nudge = match dive.repeats.see(&label) {
            wire::Nudge::Note => Some("Note: the same action ran 3 times in a row. Do not repeat it: wait for loading or try a different approach."),
            wire::Nudge::Warning => Some("Warning: the same action ran 5 times in a row. Try something clearly different or reply done with status failure."),
            wire::Nudge::Stop => return Ok(finished("stuck", &format!("Stopped: PandaDive repeated {label} without progress."), &dive)),
            wire::Nudge::None => None,
        };
        dive.history.extend(nudge.map(str::to_owned));
        let excess = dive.history.len().saturating_sub(HISTORY_KEEP);
        dive.history.drain(..excess);
        dive.prior = (!dive.fast).then(|| thumbnail(&shot.jpeg)).flatten();
    }
    unreachable!("the loop returns")
}

/// One screenshot of the target window.
struct Shot {
    jpeg: Vec<u8>,
    data: String,
    window: wire::Window,
}

async fn snapshot(call: &Call, dive: &Dive) -> Result<Shot, String> {
    let mut args = json!({"app": dive.app, "mode": "screenshot", "purpose": format!("PandaDive: {}", dive.goal)});
    if let Some(window) = &dive.window {
        args["window"] = json!(window);
    }
    let result = call.run("pandacode_computer_snapshot".into(), args).await?;
    let image = &result["_pandacodeImage"];
    let data = image["data"].as_str().ok_or("PandaDive got no screenshot of the window.")?.to_owned();
    let window = wire::window(image["text"].as_str().unwrap_or_default()).ok_or("PandaDive could not read the window's size.")?;
    let jpeg = STANDARD.decode(&data).map_err(|_| "PandaDive got an unreadable screenshot.")?;
    Ok(Shot { jpeg, data, window })
}

/// The request for one step.
fn step_body(dive: &Dive, shot: &Shot) -> Value {
    let mut history: Vec<&str> = dive.history.iter().rev().take(HISTORY_SEND).rev().map(String::as_str).collect();
    if !dive.fast {
        history.insert(0, TOOLS_NOTE);
    }
    let mut body = json!({
        "goal": dive.goal,
        "image_b64": shot.data,
        "history": history,
        "screen": {"width": shot.window.width as u64, "height": shot.window.height as u64},
        "active_app": shot.window.name,
        "step": dive.steps,
    });
    if dive.fast {
        body["mode"] = json!("fast");
        body["session_id"] = json!(dive.session_id);
        return body;
    }
    // Tools on for the server's web search; local tool kinds are answered "not available".
    body["max_actions"] = json!(3);
    body["tools"] = json!(true);
    body["actions_v2"] = json!(true);
    if let Some(prior) = &dive.prior {
        body["prior_image_b64"] = json!(prior);
    }
    if let Some(output) = &dive.tool_output {
        body["tool_output"] = output.clone();
    }
    body
}

/// One step, tried once more after a short wait when Bambooed is busy or rate limiting and
/// the call has time left for it.
/// `left`: what is left of the call's budget.
async fn step(left: &(dyn Fn() -> Duration + Sync), base: &str, key: &str, dive: &Dive, shot: &Shot, timeout: Duration) -> Result<Value, api::StepError> {
    let body = step_body(dive, shot);
    match api::step(base, key, &body, timeout).await {
        Err(api::StepError::Retry(message)) => {
            let again = left().saturating_sub(ACT_ROOM + RETRY_WAIT).min(STEP_TIMEOUT);
            if again < MIN_STEP {
                return Err(api::StepError::Retry(message));
            }
            tokio::time::sleep(RETRY_WAIT).await;
            api::step(base, key, &body, again).await
        }
        other => other,
    }
}

/// Runs a step's plan; the outcome suffix for the history line ("" when it went as asked).
async fn perform(call: &Call, dive: &mut Dive, window: &wire::Window, plan: wire::Plan) -> Result<String, String> {
    let (app, target) = (dive.app.clone(), dive.window.clone());
    let act = |mut actions: Vec<Value>| {
        actions.push(json!({"type": "wait", "ms": SETTLE_MS}));
        let mut args = json!({"app": app, "actions": actions, "snapshot": false});
        if let Some(window) = &target {
            args["window"] = json!(window);
        }
        call.run("pandacode_computer_act".into(), args)
    };
    let outcome = match plan {
        wire::Plan::Act(actions) => act(actions).await.map(|report| if report.as_str().is_some_and(|r| r.contains(" failed: ")) { " (an action failed)".to_owned() } else { String::new() }),
        wire::Plan::OpenUrl(url) if wire::is_browser(&window.bundle) && wire::safe_url(&url) => act(vec![json!({"type":"key","keys":"cmd+l"}), json!({"type":"type","text":url}), json!({"type":"key","keys":"return"}), json!({"type":"wait","ms":1000})]).await.map(|_| String::new()),
        wire::Plan::OpenUrl(_) => Ok(format!(" (not done: {} is not a browser; open_app a browser first)", window.name)),
        wire::Plan::Launch(name) => {
            let purpose = format!("PandaDive: {}", dive.goal);
            let mut launched = call.run("pandacode_computer_app".into(), json!({"action": "launch", "app": name, "purpose": purpose})).await;
            // A launch starts the app hidden; screenshots and pointer actions need its window shown
            // (PandaDive itself opens apps activated).
            if launched.is_ok() {
                launched = call.run("pandacode_computer_app".into(), json!({"action": "activate", "app": name, "purpose": purpose})).await;
            }
            if launched.is_ok() {
                dive.app = name;
                dive.window = None;
            }
            launched.map(|_| String::new())
        }
        wire::Plan::Tool(kind) => {
            dive.tool_output = Some(json!({"kind": kind, "ok": false, "output": "Not available in PandaCode: use screen actions only."}));
            Ok(" (not available)".to_owned())
        }
        wire::Plan::Answer(_) | wire::Plan::Done { .. } => Ok(String::new()),
    };
    match outcome {
        Ok(outcome) => Ok(outcome),
        Err(error) if fatal(&error) => Err(format!("{error}\n(PandaDive stopped after {} steps.)", dive.steps)),
        Err(error) => Ok(format!(" (error: {})", crate::bambooed::clean(&error, 160))),
    }
}

/// The previous screenshot, small (at most 384×288), for the next step's context.
fn thumbnail(jpeg: &[u8]) -> Option<String> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?.thumbnail(384, 288);
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 75).encode_image(&image.to_rgb8()).ok()?;
    Some(STANDARD.encode(out))
}

/// Settings: the quota while connected (`bambooed_status`).
pub(crate) async fn quota(base: &str, key: &str) -> Result<Quota, String> {
    api::quota(base, key).await
}
