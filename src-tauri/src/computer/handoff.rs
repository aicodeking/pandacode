//! Handing the computer to the user: the agent asks them to do a step themselves (sign in,
//! solve a captcha, confirm a payment) and waits. Event `computer-handoff`, answered by
//! `computer_handoff_answer`; `computer-handoff-done` when resolved by any path, the tool
//! call being dropped included. No answer in 280 s (Claude Code drops an HTTP MCP call after
//! 300 s without data), a task stop, the stop hotkey or turning computer use off all mean
//! not done; after a timeout the agent may call the handoff again to keep waiting. One
//! handoff at a time per session; `computer-handoff-done` is sent exactly once per handoff,
//! by whoever removes it (the answer, turning computer use off, or the wait ending).
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::sync::oneshot;

use super::approval::{self, Outcome};
use super::Emit;

pub const TIMEOUT: Duration = Duration::from_secs(280);
pub const MAX_REASON: usize = 300;
const DONE: &str = "computer-handoff-done";

/// Handoff id → (session, the waiting call's sender, the `computer-handoff` payload).
type Map = HashMap<String, (String, oneshot::Sender<bool>, Value)>;
static PENDING: Mutex<Option<Map>> = Mutex::new(None);

fn pending() -> std::sync::MutexGuard<'static, Option<Map>> {
    PENDING.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the agent is told; `waited` is how long the call waited for the user. Anything but
/// "finished" starts with "Not done: ".
pub fn result(outcome: Outcome<bool>, waited: Duration) -> String {
    let not_done = |message: String| super::activity::Failure::not_done(message).message;
    match outcome {
        Outcome::Answer(true) => "User finished: they say the step is done. Take a new snapshot before acting.".into(),
        Outcome::Answer(false) => not_done("User did not finish the step. Ask them what to do next.".into()),
        Outcome::TimedOut => not_done(format!("User has not finished yet (no answer in {} s). Call pandacode_computer_handoff again to keep waiting, or ask them what to do next.", waited.as_secs())),
        Outcome::Stopped => not_done("User stopped the task or computer use. Wait for the user's next turn.".into()),
    }
}

/// A handoff being waited on. However the wait ends, the tool call's future dropped by the
/// host's timeout or a cancel included, dropping it removes the request and tells the window.
struct Waiting {
    id: String,
    emit: Emit,
}
impl Drop for Waiting {
    fn drop(&mut self) {
        // An answer or turning computer use off already removed it and told the window.
        let removed = pending().as_mut().and_then(|m| m.remove(&self.id)).is_some();
        if removed {
            (self.emit)(DONE, json!({"id": self.id}));
        }
    }
}

/// A new handoff for `session`, refused while the session already waits on one. The window
/// is sent `computer-handoff` (`payload` of the new id) while the handoff is registered, so
/// nothing can end it and send `computer-handoff-done` before the window has it.
fn open(session: &str, emit: Emit, payload: impl FnOnce(&str) -> Value) -> Result<(Waiting, oneshot::Receiver<bool>), String> {
    let mut guard = pending();
    let map = guard.get_or_insert_with(HashMap::new);
    if map.values().any(|(owner, ..)| owner == session) {
        return Err("A handoff is already waiting for the user in this task; wait for it to end before asking again.".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let (sender, receiver) = oneshot::channel();
    let payload = payload(&id);
    map.insert(id.clone(), (session.to_string(), sender, payload.clone()));
    emit("computer-handoff", payload);
    Ok((Waiting { id, emit }, receiver))
}

/// Shows the handoff and waits up to `wait` (at most `TIMEOUT`, less when the call's own
/// deadline is nearer) or until `stopped()`. The reason is checked by `tools::validate`.
pub async fn request(app: &tauri::AppHandle, session: &str, target: Option<String>, reason: String, stopped: &(dyn Fn() -> bool + Sync), wait: Duration) -> Result<Outcome<bool>, String> {
    let (handle, owner) = (app.clone(), session.to_string());
    let shown = async move {
        let labels = approval::labels(&handle, owner).await;
        (labels, move || approval::attention(&handle, true))
    };
    request_with(&super::emitter(app), session, target, reason, stopped, wait, shown).await
}

/// `request` with the window events sent through `emit`; `shown` yields the task title and
/// agent, and the attention request to run once the handoff is on screen (as for an
/// approval: a hidden window is shown without taking focus, and the Dock bounces until
/// PandaCode is activated when it was hidden or minimized). The lookup and the stop
/// check come before the handoff is registered: a call stopped or dropped by then has shown
/// nothing, and no `computer-handoff-done` is ever sent for an id the window never had.
async fn request_with<A: FnOnce()>(emit: &Emit, session: &str, target: Option<String>, reason: String, stopped: &(dyn Fn() -> bool + Sync), wait: Duration, shown: impl std::future::Future<Output = ((Option<String>, String), A)>) -> Result<Outcome<bool>, String> {
    if reason.trim().chars().count() > MAX_REASON {
        return Err(format!("reason is 1 to {MAX_REASON} characters."));
    }
    // Shown as the agent's words: no control, bidi or zero-width characters.
    let reason = super::shown_text(&reason, MAX_REASON).ok_or_else(|| format!("reason is 1 to {MAX_REASON} characters."))?;
    // The app and the title too: the agent's words, and a title agents or bots may have set.
    let target = target.and_then(|name| super::shown_text(&name, approval::MAX_APP_NAME));
    let wait = wait.min(TIMEOUT);
    let ((title, agent), attention) = shown.await;
    let title = title.and_then(|title| approval::shown_title(&title));
    if stopped() {
        return Ok(Outcome::Stopped);
    }
    let payload = |id: &str| json!({"id": id, "sessionId": session, "taskTitle": title, "agent": agent, "app": target, "reason": reason, "expiresAt": super::expires_at(wait)});
    let (waiting, mut receiver) = open(session, emit.clone(), payload)?;
    attention();
    let outcome = approval::wait_for(&mut receiver, wait, stopped).await;
    drop(waiting);
    Ok(outcome)
}

pub fn answer(emit: &Emit, id: &str, done: bool) -> Result<(), String> {
    let (_, sender, _) = pending().as_mut().and_then(|m| m.remove(id)).ok_or("This handoff is no longer pending.")?;
    let _ = sender.send(done);
    emit(DONE, json!({"id": id}));
    Ok(())
}

/// Ends every handoff (computer use was turned off). The senders are dropped, not
/// answered, so each waiting call ends as stopped, never as "the user did not finish".
pub fn end_all(emit: &Emit) {
    let all = pending().take().unwrap_or_default();
    for (id, _closed) in all {
        emit(DONE, json!({"id": id}));
    }
}

/// The `computer-handoff` payloads waiting now: a window that loads after the event (a
/// reload) shows them from `computer_status`.
pub fn shown() -> Vec<Value> {
    pending().as_ref().map(|m| m.values().map(|(_, _, payload)| payload.clone()).collect()).unwrap_or_default()
}

#[cfg(test)]
pub(super) fn waiting_for_test(id: &str) -> oneshot::Receiver<bool> {
    let (sender, receiver) = oneshot::channel();
    pending().get_or_insert_with(HashMap::new).insert(id.into(), (id.into(), sender, json!({"id": id})));
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer::{tests::recorder, PENDING_TESTS};

    #[tokio::test]
    async fn handoff_resolves_by_answer_timeout_or_stop() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let mut receiver = waiting_for_test("h-done");
        answer(&emit, "h-done", true).unwrap();
        assert!(answer(&emit, "h-done", true).is_err(), "answered once");
        assert!(result(approval::wait_for(&mut receiver, TIMEOUT, || false).await, TIMEOUT).starts_with("User finished"));
        assert_eq!(events.lock().unwrap().as_slice(), [(DONE.to_string(), json!({"id": "h-done"}))]);

        let mut receiver = waiting_for_test("h-timeout");
        let outcome = approval::wait_for(&mut receiver, Duration::ZERO, || false).await;
        assert_eq!(outcome, Outcome::TimedOut);
        let told = result(outcome, Duration::from_secs(95));
        assert!(told.contains("Call pandacode_computer_handoff again"), "the agent may wait again");
        assert!(told.contains("no answer in 95 s"), "the seconds actually waited: {told}");
        assert_eq!(TIMEOUT, Duration::from_secs(280), "ends before Claude Code drops the call at 300 s");

        let mut receiver = waiting_for_test("h-stop");
        let generation = super::super::stop_generation();
        super::super::stop_all();
        let outcome = approval::wait_for(&mut receiver, TIMEOUT, || super::super::stop_generation() != generation).await;
        assert_eq!(outcome, Outcome::Stopped);
        assert!(result(outcome, TIMEOUT).contains("stopped"));
        assert!(result(Outcome::Answer(false), TIMEOUT).starts_with("Not done: User did not finish"));
        if let Some(map) = pending().as_mut() {
            map.retain(|id, _| !id.starts_with("h-"));
        }
    }

    #[tokio::test]
    async fn a_dropped_wait_removes_the_handoff_and_tells_the_window() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let (waiting, mut receiver) = open("drop-session", emit, |_| json!({})).unwrap();
        let id = waiting.id.clone();
        let call = async move {
            let _waiting = waiting;
            approval::wait_for(&mut receiver, TIMEOUT, || false).await
        };
        assert!(tokio::time::timeout(Duration::from_millis(30), call).await.is_err(), "still waiting");
        assert!(pending().as_ref().is_none_or(|m| !m.contains_key(&id)), "the request is gone");
        assert_eq!(events.lock().unwrap().as_slice(), [("computer-handoff".to_string(), json!({})), (DONE.to_string(), json!({"id": id}))]);
    }

    #[tokio::test]
    async fn a_handoff_stopped_or_dropped_before_it_shows_sends_nothing() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let labels = || async { ((None, "Agent".to_string()), || {}) };
        let stopped = || true;
        let outcome = request_with(&emit, "early-stop", None, "Sign in".into(), &stopped, TIMEOUT, labels()).await.unwrap();
        assert_eq!(outcome, Outcome::Stopped);
        let never = || false;
        let lookup = std::future::pending::<((Option<String>, String), fn())>();
        let call = request_with(&emit, "early-drop", None, "Sign in".into(), &never, TIMEOUT, lookup);
        assert!(tokio::time::timeout(Duration::from_millis(30), call).await.is_err(), "dropped during the lookup");
        assert!(events.lock().unwrap().is_empty(), "no handoff shown, so no done event either: {:?}", events.lock().unwrap());
        assert!(pending().as_ref().is_none_or(|m| m.values().all(|(owner, ..)| !owner.starts_with("early-"))));
        let bounced = std::cell::Cell::new(false);
        let call = request_with(&emit, "early-shown", None, "Sign in".into(), &never, Duration::from_millis(20), async { ((None, "Agent".to_string()), || bounced.set(true)) });
        assert_eq!(call.await.unwrap(), Outcome::TimedOut);
        let events = events.lock().unwrap();
        assert_eq!((events[0].0.as_str(), events[1].0.as_str()), ("computer-handoff", DONE), "shown, then done");
        assert!(bounced.get(), "the Dock bounces once it is on screen");
    }

    #[tokio::test]
    async fn a_waiting_handoff_is_listed_for_a_reloaded_window_until_it_ends() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let (waiting, _receiver) = open("replay-handoff", emit.clone(), |id| json!({"id": id, "app": "Safari"})).unwrap();
        let id = waiting.id.clone();
        let event = events.lock().unwrap()[0].1.clone();
        assert_eq!(shown().into_iter().find(|p| p["id"] == id.as_str()), Some(event), "the same payload as the event");
        answer(&emit, &id, true).unwrap();
        assert!(!shown().iter().any(|p| p["id"] == id.as_str()), "answered: no longer listed");
        drop(waiting);
        let (waiting, _receiver) = open("replay-handoff", emit, |id| json!({"id": id})).unwrap();
        let id = waiting.id.clone();
        drop(waiting); // the wait ended (timeout, stop or a dropped call)
        assert!(!shown().iter().any(|p| p["id"] == id.as_str()), "ended: no longer listed");
    }

    #[tokio::test]
    async fn one_handoff_per_session_and_one_done_event_each() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let (waiting, mut receiver) = open("one-session", emit.clone(), |_| json!({})).unwrap();
        let id = waiting.id.clone();
        assert!(open("one-session", emit.clone(), |_| json!({})).err().unwrap().contains("already waiting"), "a second handoff in the session");
        let (other, _other_receiver) = open("another-session", emit.clone(), |_| json!({})).expect("another session asks on its own");
        answer(&emit, &id, true).unwrap();
        assert_eq!(receiver.try_recv(), Ok(true));
        drop(waiting); // the call's wait ends after the answer
        let done = |id: &str| events.lock().unwrap().iter().filter(|(event, payload)| event == DONE && payload["id"] == id).count();
        assert_eq!(done(&id), 1, "answered: one done event, not a second from the ended wait");
        let other_id = other.id.clone();
        end_all(&emit);
        drop(other);
        assert_eq!(done(&other_id), 1, "turned off: one done event");
        let (again, _receiver) = open("one-session", emit, |_| json!({})).expect("the session may ask again once the first ended");
        drop(again);
    }

    #[tokio::test]
    async fn the_handoff_reason_is_shown_without_bidi_or_zero_width_characters() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let never = || false;
        let labels = async { ((None, "Agent".to_string()), || {}) };
        let reason = "  Sign\u{200B}in\u{202E}evil\u{2066}\n now\u{FEFF} ".to_string();
        let outcome = request_with(&emit, "clean-reason", None, reason, &never, Duration::from_millis(20), labels).await.unwrap();
        assert_eq!(outcome, Outcome::TimedOut);
        let shown = events.lock().unwrap()[0].clone();
        assert_eq!(shown.1["reason"], "Sign in evil now", "{shown:?}");
        let only_spoof = request_with(&emit, "clean-empty", None, "\u{202E}\u{200B}".into(), &never, TIMEOUT, async { ((None, "Agent".to_string()), || {}) });
        assert_eq!(only_spoof.await.unwrap_err(), format!("reason is 1 to {MAX_REASON} characters."));
    }

    #[tokio::test]
    async fn the_handoff_app_is_shown_without_bidi_or_control_characters() {
        let _serial = PENDING_TESTS.lock().await;
        let (emit, events) = recorder();
        let never = || false;
        let title = Some(format!("Pay\u{202E}gnp.exe\u{200B}\n{}", "x".repeat(200)));
        let labels = async { ((title, "Agent".to_string()), || {}) };
        let app = Some("Safari\u{202E}txt.exe\u{200B}\nChoose Always".to_string());
        request_with(&emit, "clean-app", app, "Sign in".into(), &never, Duration::from_millis(20), labels).await.unwrap();
        let spoof = Some("\u{202E}\u{FEFF}".to_string());
        request_with(&emit, "clean-app-empty", spoof, "Sign in".into(), &never, Duration::from_millis(20), async { ((Some("\u{202E}".into()), "Agent".to_string()), || {}) }).await.unwrap();
        let events = events.lock().unwrap();
        let shown: Vec<&Value> = events.iter().filter(|(event, _)| event == "computer-handoff").map(|(_, payload)| payload).collect();
        assert_eq!(shown[0]["app"], "Safari txt.exe Choose Always");
        let title = shown[0]["taskTitle"].as_str().unwrap();
        assert!(title.starts_with("Pay gnp.exe xxx") && title.chars().count() == approval::MAX_TITLE, "{title}");
        assert_eq!(shown[1]["app"], Value::Null, "nothing left after cleaning");
        assert_eq!(shown[1]["taskTitle"], Value::Null);
    }
}
