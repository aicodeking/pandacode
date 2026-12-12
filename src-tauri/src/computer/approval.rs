//! Per-app approval: the first use of an app in a session asks the user (event
//! `computer-approval`, answered by `computer_approval_answer`): once, session, always or
//! deny. Each request has a scope: `view` (a snapshot only reads) or `act` (actions and app
//! control); a grant covers its scope, and an act grant covers view too. No answer in 120 s,
//! a task stop, the stop hotkey or turning computer use off all refuse the call; the user's
//! deny and no answer count as denied ("Denied: "), the rest as not done ("Not done: "). "Always" and session grants skip the prompt only while the user is at the Mac
//! (`present`): a turn nobody watches (a queued schedule or Connect message, a team worker,
//! a machine wake) gets the prompt, which times out to deny. Calls of one session for the same app while a prompt is open share that
//! prompt. A call that stops waiting by any path, the tool call being dropped included,
//! leaves the prompt; the last one to leave closes it (`computer-approval-done`).
use serde_json::json;
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tauri::Manager;
use tokio::{sync::oneshot, time::Instant};

use super::activity::Failure;
use super::Emit;

const TIMEOUT: Duration = Duration::from_secs(120);
const TICK: Duration = Duration::from_millis(250);
const DONE: &str = "computer-approval-done";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Once,
    Session,
    Always,
    Deny,
}
impl Decision {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "once" => Self::Once,
            "session" => Self::Session,
            "always" => Self::Always,
            "deny" => Self::Deny,
            _ => return None,
        })
    }
}

/// What a request lets the agent do with the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Read the window (snapshot).
    View,
    /// Act in it and control the app; covers view. Entries saved before scopes are act.
    #[default]
    Act,
}
impl Scope {
    /// Whether a grant of `self` covers a request for `wanted`.
    pub fn covers(self, wanted: Scope) -> bool {
        self == Scope::Act || self == wanted
    }
}

struct Pending {
    /// One per waiting call; the answer goes to all of them.
    senders: Vec<oneshot::Sender<Decision>>,
    session: String,
    bundle_id: String,
    scope: Scope,
    name: String,
    /// When the prompt closes; calls that join it later wait only until then.
    deadline: Instant,
    expires_at: u64,
    /// The stop generation when it opened: a session or always answer to a prompt opened
    /// before a stop counts only once (`answer_with`).
    generation: u64,
    /// The `computer-approval` payload once shown, for a window that loads later (`shown`).
    shown: Option<serde_json::Value>,
}
static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

fn pending() -> std::sync::MutexGuard<'static, Option<HashMap<String, Pending>>> {
    PENDING.lock().unwrap_or_else(|p| p.into_inner())
}

/// A joined or opened prompt.
struct Joined {
    id: String,
    receiver: oneshot::Receiver<Decision>,
    /// This call opened it, so it shows it.
    opened: bool,
    deadline: Instant,
    expires_at: u64,
    /// The prompt closes before this call's own wait would end: its opener had less time.
    cut_short: bool,
}

/// Joins the open prompt of `session` for `bundle` and `scope`, or opens one that closes
/// after `wait`. A prompt nobody waits on any more is never joined: it is closed (and the
/// window told) and a new one opens.
fn join(session: &str, bundle: &str, scope: Scope, name: &str, wait: Duration, emit: &Emit) -> Joined {
    let (sender, receiver) = oneshot::channel();
    let own = Instant::now() + wait;
    let mut guard = pending();
    let map = guard.get_or_insert_with(HashMap::new);
    let mut stale = None;
    if let Some((id, open)) = map.iter_mut().find(|(_, p)| p.session == session && p.bundle_id == bundle && p.scope == scope) {
        open.senders.retain(|s| !s.is_closed());
        // A prompt from before a stop belongs to stopped calls: never joined by a later one.
        if open.senders.is_empty() || Instant::now() >= open.deadline || open.generation != super::stop_generation() {
            stale = Some(id.clone());
        } else {
            open.senders.push(sender);
            return Joined { id: id.clone(), receiver, opened: false, deadline: open.deadline, expires_at: open.expires_at, cut_short: open.deadline < own };
        }
    }
    if let Some(old) = &stale {
        // Dropped, not answered: a call still waiting on it ends as stopped (not done),
        // never as the user's deny.
        drop(map.remove(old));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let (deadline, expires_at) = (own, super::expires_at(wait));
    map.insert(id.clone(), Pending { senders: vec![sender], session: session.into(), bundle_id: bundle.into(), scope, name: name.into(), deadline, expires_at, generation: super::stop_generation(), shown: None });
    drop(guard);
    if let Some(old) = stale {
        emit(DONE, json!({"id": old}));
    }
    Joined { id, receiver, opened: true, deadline, expires_at, cut_short: false }
}

/// A call stops waiting. True when it was the last one, so the prompt is gone.
fn leave(id: &str) -> bool {
    let mut guard = pending();
    let Some(map) = guard.as_mut() else { return false };
    let Some(open) = map.get_mut(id) else { return false };
    open.senders.retain(|sender| !sender.is_closed());
    if open.senders.is_empty() {
        map.remove(id);
        return true;
    }
    false
}

/// One call waiting on a prompt. However it ends (answer, timeout, stop, or the tool call's
/// future dropped by the host's timeout or a cancel), dropping it leaves the prompt, and the
/// last call to leave closes it and tells the window.
struct Waiting {
    id: String,
    receiver: Option<oneshot::Receiver<Decision>>,
    emit: Emit,
}
impl Waiting {
    async fn wait(&mut self, deadline: Instant, stopped: impl Fn() -> bool) -> Outcome<Decision> {
        match self.receiver.as_mut() {
            Some(receiver) => wait_for(receiver, deadline.saturating_duration_since(Instant::now()), stopped).await,
            None => Outcome::Stopped,
        }
    }
}
impl Drop for Waiting {
    fn drop(&mut self) {
        // Closes this call's sender first, so `leave` sees it gone.
        self.receiver.take();
        if leave(&self.id) {
            (self.emit)(DONE, json!({"id": self.id}));
        }
    }
}

/// Apps allowed for the rest of a session: (session id, bundle id) and the scope granted.
static SESSION: Mutex<Option<HashMap<(String, String), Scope>>> = Mutex::new(None);

fn session_allowed(session: &str, bundle: &str, scope: Scope) -> bool {
    SESSION.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|map| map.get(&(session.to_string(), bundle.to_string())).copied()).is_some_and(|granted| granted.covers(scope))
}
/// Forgets every session grant (computer use was turned off).
pub fn clear_sessions() {
    SESSION.lock().unwrap_or_else(|p| p.into_inner()).take();
}
/// Forgets the session grants of `bundle` in every session: its "always" entry was removed
/// or narrowed in Settings, and the session grant that answer made must not outlive it.
pub fn revoke_sessions(bundle: &str) {
    if let Some(map) = SESSION.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        map.retain(|(_, granted), _| granted != bundle);
    }
}
fn allow_session(session: &str, bundle: &str, scope: Scope) {
    let mut guard = SESSION.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= 4096 {
        map.clear();
    }
    let granted = map.entry((session.to_string(), bundle.to_string())).or_insert(scope);
    if scope.covers(*granted) {
        *granted = scope;
    }
}

/// Input within this long, on an unlocked screen, counts as someone at the Mac.
const PRESENT_IDLE_SECS: f64 = 300.0;

/// Whether someone is at the Mac: input in the last 5 minutes and the screen not locked.
pub fn present(idle_secs: f64, locked: bool) -> bool {
    !locked && idle_secs < PRESENT_IDLE_SECS
}

#[cfg(target_os = "macos")]
fn user_present() -> bool {
    let (idle, locked) = super::mac::apps::presence();
    present(idle, locked)
}
#[cfg(not(target_os = "macos"))]
fn user_present() -> bool {
    false
}

/// Whether an "always" or session grant covers the request and may skip the prompt. A stop
/// clears the session grants (`stop_all`), so one given after it is honored; "always"
/// entries skip nothing after a stop until computer use is turned back on
/// (`stopped_since_enabled`), so a turn that starts after the stop asks first.
fn granted_now(session: &str, bundle: &str, scope: Scope) -> bool {
    session_allowed(session, bundle, scope) || (!super::stopped_since_enabled() && super::settings().allowed_apps.iter().any(|a| a.bundle_id == bundle && a.scope.covers(scope)))
}

/// Whether the user lets `session` drive `bundle` with `scope` now, asking when needed.
/// `stopped`: the call's stop check; `deadline`: when the call must stop, which also ends the
/// wait for an answer.
#[allow(clippy::too_many_arguments)]
pub async fn gate(app: &tauri::AppHandle, session: &str, bundle: &str, name: &str, purpose: Option<&str>, scope: Scope, stopped: &(dyn Fn() -> bool + Sync), deadline: std::time::Instant) -> Result<(), Failure> {
    let granted = granted_now(session, bundle, scope);
    // The presence check calls into the window server: off the async runtime.
    let skip = granted && crate::blocking(|| Ok(user_present())).await.unwrap_or(false);
    let (handle, owner) = (app.clone(), session.to_string());
    let shown = async move {
        attention(&handle, true);
        labels(&handle, owner).await
    };
    gate_with(&super::emitter(app), session, bundle, name, purpose, scope, stopped, Instant::from_std(deadline), skip, shown).await
}

/// The longest stated purpose shown in a prompt, in characters.
pub const MAX_PURPOSE: usize = 120;

/// The agent's `purpose` argument as the prompt shows it (`super::shown_text`), at most
/// `MAX_PURPOSE` characters; `None` when nothing is left. The window shows it as the agent's
/// words, escaped.
pub fn purpose(text: Option<&str>) -> Option<String> {
    super::shown_text(text?, MAX_PURPOSE)
}

/// The longest app name shown in a prompt, in characters.
pub(super) const MAX_APP_NAME: usize = 80;

/// `gate` with the grant and presence decided (`skip`) and the window events sent through
/// `emit`; `shown` yields the task title and agent for a prompt this call may open. It runs
/// before the call joins or opens the prompt, so the call that opens it shows it at once: a
/// call dropped during the lookup has not joined, and never leaves a prompt nobody sees.
/// The user's deny and an unanswered prompt are `denied`; a stop or the call's deadline is
/// not done.
#[allow(clippy::too_many_arguments)]
async fn gate_with(emit: &Emit, session: &str, bundle: &str, name: &str, purpose: Option<&str>, scope: Scope, stopped: &(dyn Fn() -> bool + Sync), deadline: Instant, skip: bool, shown: impl std::future::Future<Output = (Option<String>, String)>) -> Result<(), Failure> {
    let halted = || Failure::not_done(format!("Stopped while waiting for the user's OK to use {name}: the task or computer use was stopped, or the tool call ran out of time."));
    // A stop that came before the prompt opens shows no prompt.
    if stopped() {
        return Err(halted());
    }
    if skip {
        return Ok(());
    }
    let (title, agent) = shown.await;
    if stopped() {
        return Err(halted());
    }
    // A call that joined a prompt its opener had less time for (the window cannot move a
    // prompt's deadline) asks again with its own time once that prompt runs out unanswered.
    let outcome = loop {
        let wait = TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
        let joined = join(session, bundle, scope, name, wait, emit);
        let mut waiting = Waiting { id: joined.id.clone(), receiver: Some(joined.receiver), emit: emit.clone() };
        if joined.opened {
            let payload = json!({"id": joined.id, "sessionId": session, "taskTitle": title.as_deref().and_then(shown_title), "agent": agent, "app": super::shown_text(name, MAX_APP_NAME).unwrap_or_else(|| bundle.to_string()), "bundleId": bundle, "scope": scope, "purpose": purpose, "expiresAt": joined.expires_at, "afterStop": super::stopped_since_enabled()});
            if let Some(open) = pending().as_mut().and_then(|m| m.get_mut(&joined.id)) {
                open.shown = Some(payload.clone());
            }
            emit("computer-approval", payload);
        }
        let outcome = waiting.wait(joined.deadline.min(deadline), stopped).await;
        drop(waiting);
        if !(outcome == Outcome::TimedOut && joined.cut_short && Instant::now() < deadline) {
            break outcome;
        }
    };
    // `answer` already applied a session or always grant.
    let verb = if scope == Scope::View { "reading" } else { "driving" };
    match outcome {
        Outcome::Answer(Decision::Once | Decision::Session | Decision::Always) => Ok(()),
        Outcome::Answer(Decision::Deny) => Err(Failure::denied(format!("The user did not allow {verb} {name}. Do not retry it without asking."))),
        // The call's own deadline ended the wait: not the user's answer.
        Outcome::TimedOut if Instant::now() >= deadline => Err(halted()),
        Outcome::TimedOut => Err(Failure::denied(format!("The user did not answer the request to use {name} in time. Ask them before trying again."))),
        Outcome::Stopped => Err(halted()),
    }
}

/// The `computer-approval` payloads of the prompts open now: a window that loads after the
/// event (a reload) shows them from `computer_status`.
pub fn shown() -> Vec<serde_json::Value> {
    pending().as_ref().map(|m| m.values().filter_map(|p| p.shown.clone()).collect()).unwrap_or_default()
}

/// How a wait for the user ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<T> {
    Answer(T),
    TimedOut,
    /// The task or computer use was stopped, or the request was dropped.
    Stopped,
}

/// Waits for the user's answer until `timeout` passes or `stopped()` turns true (checked
/// every 250 ms and before the first wait).
pub async fn wait_for<T>(receiver: &mut oneshot::Receiver<T>, timeout: Duration, stopped: impl Fn() -> bool) -> Outcome<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if stopped() {
            return Outcome::Stopped;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Outcome::TimedOut;
        }
        match tokio::time::timeout(left.min(TICK), &mut *receiver).await {
            Ok(Ok(answer)) => return Outcome::Answer(answer),
            Ok(Err(_)) => return Outcome::Stopped,
            Err(_) => {}
        }
    }
}

/// Makes a request seen when the main window is not focused: a hidden window is shown
/// (without taking focus from the user's app), and the Dock icon bounces, until PandaCode is
/// activated when `urgent` (an approval) and the window was hidden or minimized, else once.
pub fn attention(app: &tauri::AppHandle, urgent: bool) {
    let Some(window) = app.get_webview_window("main") else { return };
    if window.is_focused().unwrap_or(false) {
        return;
    }
    let hidden = !window.is_visible().unwrap_or(true);
    let away = hidden || window.is_minimized().unwrap_or(false);
    if hidden {
        let _ = window.show();
    }
    let kind = if urgent && away { tauri::UserAttentionType::Critical } else { tauri::UserAttentionType::Informational };
    let _ = window.request_user_attention(Some(kind));
}

pub fn answer(app: &tauri::AppHandle, id: &str, decision: &str) -> Result<(), String> {
    let decision = Decision::parse(decision).ok_or("decision is once, session, always or deny")?;
    let emit = super::emitter(app);
    answer_with(&emit, id, decision, |bundle, name, scope| super::allow_always(&emit, bundle, name, scope))
}

/// Applies the user's answer here, not in the waiting call, so a session or always grant
/// lands even when that call is about to give up. Saving "always" can fail: the decision is
/// still delivered, but the error comes back without `computer-approval-done`, so the window
/// keeps the prompt to show that it was not remembered. A prompt opened before the latest
/// stop grants nothing past its own call: a session or always answer counts as once, so a
/// click just after the stop leaves no grant behind.
fn answer_with(emit: &Emit, id: &str, decision: Decision, always: impl FnOnce(&str, &str, Scope) -> Result<(), String>) -> Result<(), String> {
    let pending = take(id).ok_or("This approval request is no longer pending.")?;
    let decision = match decision {
        Decision::Session | Decision::Always if pending.generation != super::stop_generation() => Decision::Once,
        decision => decision,
    };
    // A task or always grant to act covers viewing: the same task's view prompt for the app
    // is answered with it, so the user is not asked twice.
    let covered = if matches!(decision, Decision::Session | Decision::Always) && pending.scope == Scope::Act { take_where(|p| p.session == pending.session && p.bundle_id == pending.bundle_id && p.scope == Scope::View) } else { Vec::new() };
    for (view, open) in covered {
        deliver(open, Decision::Session);
        emit(DONE, json!({"id": view}));
    }
    let saved = match decision {
        Decision::Session => {
            grant_session(&pending, || {});
            Ok(())
        }
        Decision::Always => {
            grant_session(&pending, || {});
            always(&pending.bundle_id, &pending.name, pending.scope)
        }
        Decision::Once | Decision::Deny => Ok(()),
    };
    deliver(pending, decision);
    saved.map_err(|error| format!("Allowed for this task, but not remembered: {error}"))?;
    emit(DONE, json!({"id": id}));
    Ok(())
}

/// The session grant of an answer to `pending`. A stop that lands after `answer_with` checked
/// the generation, while the grant is made, takes it back: the generation is read again once
/// it is in. `between` runs right after the grant (a test's stop).
fn grant_session(pending: &Pending, between: impl FnOnce()) {
    allow_session(&pending.session, &pending.bundle_id, pending.scope);
    between();
    if pending.generation != super::stop_generation() {
        if let Some(map) = SESSION.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            map.remove(&(pending.session.clone(), pending.bundle_id.clone()));
        }
    }
}

/// Closes every open prompt (computer use was turned off). Its senders are dropped, not
/// answered, so each waiting call ends as stopped (not done), never as the user's deny.
pub fn deny_all(emit: &Emit) {
    for (id, _closed) in take_where(|_| true) {
        emit(DONE, json!({"id": id}));
    }
}

fn take(id: &str) -> Option<Pending> {
    pending().as_mut().and_then(|m| m.remove(id))
}
/// Removes and returns the open prompts that match.
fn take_where(matches: impl Fn(&Pending) -> bool) -> Vec<(String, Pending)> {
    let mut guard = pending();
    let Some(map) = guard.as_mut() else { return Vec::new() };
    let ids: Vec<String> = map.iter().filter(|(_, open)| matches(open)).map(|(id, _)| id.clone()).collect();
    ids.into_iter().filter_map(|id| map.remove(&id).map(|open| (id, open))).collect()
}
fn deliver(pending: Pending, decision: Decision) {
    for sender in pending.senders {
        let _ = sender.send(decision);
    }
}

/// `task` off the async runtime (the store lock may be held by slow work).
pub(super) async fn labels(app: &tauri::AppHandle, session: String) -> (Option<String>, String) {
    let app = app.clone();
    crate::blocking(move || Ok(task(&app, &session))).await.unwrap_or_else(|_: String| (None, super::cursor::harness_label(None)))
}

/// The task's title and harness by name ("Claude Code", or "Agent"), in one store lookup.
/// Blocks on the store: call it from a blocking thread.
pub(super) fn task(app: &tauri::AppHandle, session: &str) -> (Option<String>, String) {
    let found = app.try_state::<crate::AppState>().and_then(|state| state.store.lock().ok().and_then(|store| store.session(session).ok()));
    let provider = found.as_ref().map(|task| task.provider.as_str());
    (found.as_ref().and_then(|task| shown_title(&task.title)), super::cursor::harness_label(provider))
}

/// The most of a task title a prompt or handoff shows.
pub(super) const MAX_TITLE: usize = 120;

/// A task title as a prompt shows it (`shown_text`): titles can come from agent or bot text.
pub(super) fn shown_title(title: &str) -> Option<String> {
    super::shown_text(title, MAX_TITLE)
}

#[cfg(test)]
pub(super) fn grant_for_test(session: &str, bundle: &str) {
    allow_session(session, bundle, Scope::Act);
}
#[cfg(test)]
pub(super) fn granted_for_test(session: &str, bundle: &str) -> bool {
    session_allowed(session, bundle, Scope::View)
}

#[cfg(test)]
pub(super) fn join_for_test(session: &str, bundle: &str, name: &str, emit: &Emit) -> (String, oneshot::Receiver<Decision>, bool, u64) {
    let joined = join(session, bundle, Scope::Act, name, TIMEOUT, emit);
    (joined.id, joined.receiver, joined.opened, joined.expires_at)
}

#[cfg(test)]
mod tests;
