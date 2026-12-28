//! Who a turn is for. Host computer tools attach only to turns a person at this Mac started
//! ("attended"); every other turn (a schedule, Connect, a bot, an agent tool, a wake) is
//! unattended. Only native code decides, it always fails closed (an unknown origin is
//! unattended), and this module holds every record it decides from:
//!
//! - queue entries handed out to the webview and their origin ([`mark_taken`], [`send_origin`]),
//! - each task's last run origin, for automatic follow-ups ([`record_run`], [`send_origin`]),
//! - team runs someone here started ([`set_team`], [`team_unattended`]), and workers an
//!   unattended run left behind ([`keep_workers_unattended`], [`team_launch_origin`]),
//! - running tasks whose host has computer tools ([`computer_run`]),
//! - accepted unattended steers awaiting their outcome ([`steer_sent`], [`steer_settled`]).
//!
//! Records are dropped when they settle, and [`forget_session`] drops a deleted task's (and
//! its remembered computer-use state).

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Who started a turn. Launch helpers take this rather than a bare bool, so a new launch path
/// has to choose one.
/// No `Default` and no `From<bool>` (`origin_has_no_implicit_constructor`): every path names
/// an origin, or reads a native record through `from_unattended`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Someone at this Mac wrote it (the composer, a click in the window).
    Attended,
    /// Nobody here did: no host computer tools.
    Unattended,
}

impl Origin {
    pub fn from_unattended(unattended: bool) -> Self {
        if unattended { Self::Unattended } else { Self::Attended }
    }

    pub fn is_unattended(self) -> bool {
        self == Self::Unattended
    }
}


/// A poisoned lock still holds a usable map.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Queue entries `message_queue::take` handed out, entry id → (task, [`entry_digest`], origin),
/// until their delivery succeeds ([`delivered`]) or the entry goes back to its queue ([`take_back`]).
static TAKEN: LazyLock<Mutex<HashMap<String, Taken>>> = LazyLock::new(Default::default);
/// A taken entry's task, content digest and origin.
type Taken = (String, Digest, Origin);

/// A queue entry's content as taken: a restore with other text or attachments is a new entry.
pub(crate) type Digest = [u8; 32];

pub(crate) fn entry_digest(text: &str, attachments: &serde_json::Value) -> Digest {
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    hasher.update((text.len() as u64).to_le_bytes());
    hasher.update(text.as_bytes());
    hasher.update(attachments.to_string().as_bytes());
    hasher.finalize().into()
}
/// Each task's last launched run's origin, recorded at launch. A follow-up after a restart
/// finds none and is unattended.
static RUN_ORIGINS: LazyLock<Mutex<HashMap<String, Origin>>> = LazyLock::new(Default::default);
/// Team runs someone at this Mac started, by lead. Every other team run is unattended,
/// including one that goes on after an app restart.
// ponytail: in memory, so a team running across a restart loses computer tools until the
// user sends it a new objective (fail closed); persist on TeamSnapshot if that bites.
static ATTENDED_TEAMS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// Worker sessions (workers, Council seats) that existed while their team was unattended:
/// their prompts and transcripts came from text nobody here wrote, so a later attended
/// objective never lifts them (a Resume or a follow-up relaunches them unattended).
// ponytail: kept until the session is deleted, so such a worker never gets computer tools
// again (fail closed); scope by objective if that bites.
static UNATTENDED_WORKERS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// Running tasks whose tool host has computer tools, by a run number never reused, so an
/// ending run never clears a newer run's mark.
static COMPUTER_RUNS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
static NEXT_RUN: AtomicU64 = AtomicU64::new(0);
/// Accepted unattended steers whose outcome is not reported yet, steer id → task.
static UNATTENDED_STEERS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

/// Records an entry `message_queue::take` handed out, so its delivery keeps its origin.
pub(crate) fn mark_taken(entry_id: &str, session_id: &str, digest: Digest, origin: Origin) {
    lock(&TAKEN).insert(entry_id.to_owned(), (session_id.to_owned(), digest, origin));
}

/// The delivery of `queue_entry_id` launched: nothing will restore it, so its record goes.
pub(crate) fn delivered(queue_entry_id: Option<&str>) {
    if let Some(id) = queue_entry_id {
        lock(&TAKEN).remove(id);
    }
}

/// The content digest an entry was taken with, while its delivery is under way.
pub(crate) fn taken_digest(entry_id: &str) -> Option<Digest> {
    lock(&TAKEN).get(entry_id).map(|(_, digest, _)| *digest)
}

/// A taken entry goes back to its queue: whether it is unattended. An entry native code never
/// handed out is, and so is one restored to another task or with other content than it was
/// taken with (the webview names the id, but never lifts other text onto it).
pub(crate) fn take_back(entry_id: &str, session_id: &str, digest: Digest) -> bool {
    lock(&TAKEN).remove(entry_id).is_none_or(|(task, taken, origin)| task != session_id || taken != digest || origin.is_unattended())
}

/// The origin of a webview send (`send_message`, `architect_start`, `queue_add`). Unattended
/// unless native records say otherwise or the webview passes `attended: true` (only the
/// composer, banner clicks and /btw do):
/// - a `queue_entry_id` takes the entry's origin as `take` recorded it; an entry never
///   handed out (or restored since) is unattended. Claimed by entry, so a send of anything
///   else in between never consumes or carries it. Not removed here: a failed delivery's
///   `queue_restore` still needs it.
/// - an automatic `follow_up` (continue after a limit, a turn-check repair) takes the task's
///   last run origin ([`follow_up_unattended`]).
///
/// Both only make a send stricter or inherit; neither lets `attended` override a record.
/// `attended: false` (what web access forces on every tab's send) is unattended whatever the
/// records say: it can only make a send stricter.
pub(crate) fn send_origin(session_id: &str, queue_entry_id: Option<&str>, follow_up: Option<bool>, attended: Option<bool>) -> Origin {
    if attended == Some(false) {
        return Origin::Unattended;
    }
    let follow_up = follow_up == Some(true);
    let unattended = match queue_entry_id {
        // An entry delivered to another task than it was taken for is unattended.
        Some(id) => lock(&TAKEN).get(id).is_none_or(|(task, _, origin)| task != session_id || origin.is_unattended()),
        None => !follow_up && attended != Some(true),
    };
    Origin::from_unattended(unattended || (follow_up && follow_up_unattended(session_id)))
}

/// The origin of a `task_goal` turn: the window's goal dialog passes `attended: true` (the
/// person at this Mac); a web access tab's (`attended: false`) or a missing flag is unattended.
pub(crate) fn goal_origin(attended: Option<bool>) -> Origin {
    Origin::from_unattended(attended != Some(true))
}

/// The origin of a `task_goal` launch: a Set is [`goal_origin`]; Pause, Resume and Clear
/// continue an objective someone else may have set, so they take the task's recorded
/// follow-up origin ([`retry_origin`]). Unknown is unattended.
pub(crate) fn goal_request_origin(session_id: &str, request: &crate::goal_state::GoalRequest, attended: Option<bool>) -> Origin {
    match request {
        crate::goal_state::GoalRequest::Set { .. } => goal_origin(attended),
        _ => retry_origin(session_id, attended),
    }
}

/// The origin of `retry_last_turn`: the failed run's ([`follow_up_unattended`]), or
/// unattended for a web access tab's retry (`attended: false`).
pub(crate) fn retry_origin(session_id: &str, attended: Option<bool>) -> Origin {
    Origin::from_unattended(attended == Some(false) || follow_up_unattended(session_id))
}

/// A team Resume, limit clear or resume-at-reset from a web access tab (`attended: false`)
/// wakes the task unattended, as Connect's does; the window's keeps the task's origin.
pub(crate) fn resume_team(lead: &str, attended: Option<bool>) {
    if attended == Some(false) {
        wake_unattended(lead);
    }
}

/// Nobody at this Mac woke the task (Connect, a web access tab): its next wake is unattended,
/// whether a held team goes on or a solo task's follow-up (`followUp: true`) continues it.
pub(crate) fn wake_unattended(session_id: &str) {
    set_team(session_id, Origin::Unattended);
    record_run(session_id, Origin::Unattended);
}

pub(crate) fn record_run(session_id: &str, origin: Origin) {
    lock(&RUN_ORIGINS).insert(session_id.to_owned(), origin);
}

/// Whether an automatic follow-up of the task is unattended: its last run's origin, or
/// unattended when no run was recorded.
pub(crate) fn follow_up_unattended(session_id: &str) -> bool {
    lock(&RUN_ORIGINS).get(session_id).is_none_or(|origin| origin.is_unattended())
}

pub(crate) fn set_team(lead: &str, origin: Origin) {
    let mut teams = lock(&ATTENDED_TEAMS);
    match origin {
        Origin::Unattended => teams.remove(lead),
        Origin::Attended => teams.insert(lead.to_owned()),
    };
}

/// Before a new objective sets the team's origin: if the team is unattended now, its existing
/// workers stay unattended for good (see [`UNATTENDED_WORKERS`]).
pub(crate) fn keep_workers_unattended<'a>(lead: &str, workers: impl IntoIterator<Item = &'a str>) {
    if team_unattended(lead) {
        lock(&UNATTENDED_WORKERS).extend(workers.into_iter().map(str::to_owned));
    }
}

/// A sub-worker dispatched by a pinned worker runs that worker's text: it is pinned too.
pub(crate) fn pin_sub_worker(parent: &str, sub_worker: &str) {
    let mut pinned = lock(&UNATTENDED_WORKERS);
    if pinned.contains(parent) {
        pinned.insert(sub_worker.to_owned());
    }
}

/// The origin of one launch (`session_id`: the lead or a worker, a Council seat) of the team
/// run led by `lead`: the run's origin, or unattended for a worker an unattended run left.
pub(crate) fn team_launch_origin(lead: &str, session_id: &str) -> Origin {
    let pinned = session_id != lead && lock(&UNATTENDED_WORKERS).contains(session_id);
    Origin::from_unattended(pinned || team_unattended(lead))
}

/// [`team_launch_origin`], or unattended when the launch's prompt folds queued text nobody at
/// this Mac wrote (`queued`: the lead's wake with computer use off, see `architect::wake_lead`).
pub(crate) fn queued_launch_origin(lead: &str, session_id: &str, queued: Origin) -> Origin {
    Origin::from_unattended(queued.is_unattended() || team_launch_origin(lead, session_id).is_unattended())
}

/// Whether the team run led by `lead` was started by nobody at this Mac.
pub(crate) fn team_unattended(lead: &str) -> bool {
    !lock(&ATTENDED_TEAMS).contains(lead)
}

/// Records, for the life of the returned guard (the run), whether a run's host has computer tools.
pub(crate) fn computer_run(session_id: &str, has_computer_tools: bool) -> ComputerRun {
    let key = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
    let mut runs = lock(&COMPUTER_RUNS);
    if has_computer_tools {
        runs.insert(session_id.to_owned(), key);
    } else {
        runs.remove(session_id);
    }
    ComputerRun { session_id: session_id.to_owned(), key }
}

pub(crate) fn has_computer_run(session_id: &str) -> bool {
    lock(&COMPUTER_RUNS).contains_key(session_id)
}

pub(crate) const APPROVE_ON_THE_MAC: &str = "Approve this on the Mac: it lets an agent control an app.";

/// An unattended caller (a paired device or a web-access tab) never approves a computer tool:
/// not when the request names one, and not in a run that has computer tools at all. Declining
/// is not checked here and stays allowed.
pub(crate) fn refuse_computer_approval(request: Option<&crate::providers::AgentEvent>, session_id: &str) -> Result<(), String> {
    // An event that can't be read counts as naming one.
    let names_computer = request.is_some_and(|event| serde_json::to_string(event).map_or(true, |text| text.contains("pandacode_computer_")));
    if names_computer || has_computer_run(session_id) {
        return Err(APPROVE_ON_THE_MAC.into());
    }
    Ok(())
}

/// An unattended answer that carries text never goes into a run that can use computer tools,
/// like a steer (declining or cancelling still does).
pub(crate) fn allow_unattended_answer(session_id: &str, response: &serde_json::Value) -> Result<(), String> {
    if declines_input(response) {
        return Ok(());
    }
    crate::message_queue::refuse_unattended_into_computer_run(session_id, Origin::Unattended)
}

/// Whether a user-input response only cancels or declines the question
/// (`{action: "cancel" | "decline"}`, or a questions form sent back with no answers).
pub(crate) fn declines_input(response: &serde_json::Value) -> bool {
    matches!(response["action"].as_str(), Some("cancel" | "decline"))
        || (response.get("action").is_none() && response["answers"].as_object().is_some_and(|answers| answers.is_empty()))
}

/// The pending request `request_id` of a running `session_id`, for [`refuse_computer_approval`].
pub(crate) fn pending_request(state: &crate::AppState, session_id: &str, request_id: &str) -> Result<Option<crate::providers::AgentEvent>, String> {
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
    let Some(agent) = agents.get(session_id) else { return Ok(None) };
    let requests = agent.pending_requests.lock().map_err(|e| e.to_string())?;
    Ok(requests.get(request_id).cloned())
}

pub(crate) struct ComputerRun {
    session_id: String,
    key: u64,
}

impl Drop for ComputerRun {
    fn drop(&mut self) {
        let mut runs = lock(&COMPUTER_RUNS);
        if runs.get(&self.session_id) == Some(&self.key) {
            runs.remove(&self.session_id);
        }
    }
}

/// An unattended steer was sent to the run; its outcome is settled by [`steer_settled`].
pub(crate) fn steer_sent(steer_id: &str, session_id: &str) {
    lock(&UNATTENDED_STEERS).insert(steer_id.to_owned(), session_id.to_owned());
}

/// The sender kept or re-queued its own copy (a timeout or an error reply), so a later
/// `failed` for this steer must not queue it again.
pub(crate) fn steer_abandoned(steer_id: &str) {
    lock(&UNATTENDED_STEERS).remove(steer_id);
}

/// A run reported a steer's outcome: whether it was one of [`steer_sent`]'s, now forgotten.
pub(crate) fn steer_settled(steer_id: &str) -> bool {
    lock(&UNATTENDED_STEERS).remove(steer_id).is_some()
}

/// Drops every record of a deleted task.
pub(crate) fn forget_session(session_id: &str) {
    lock(&TAKEN).retain(|_, (session, _, _)| session != session_id);
    lock(&UNATTENDED_STEERS).retain(|_, session| session != session_id);
    lock(&RUN_ORIGINS).remove(session_id);
    lock(&ATTENDED_TEAMS).remove(session_id);
    lock(&UNATTENDED_WORKERS).remove(session_id);
    crate::computer::forget_session(session_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_DIGEST: Digest = [0; 32];

    fn task() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    #[test]
    fn a_window_goal_control_takes_the_recorded_origin() {
        use crate::goal_state::GoalRequest;
        let task = task();
        let set = GoalRequest::Set { objective: "Ship".into(), token_budget: None };
        assert_eq!(goal_request_origin(&task, &set, Some(true)), Origin::Attended, "the window's own Set");
        assert_eq!(goal_request_origin(&task, &set, None), Origin::Unattended, "a Set without the flag");
        assert_eq!(goal_request_origin(&task, &set, Some(false)), Origin::Unattended);
        assert_eq!(goal_request_origin(&task, &GoalRequest::Pause, None), Origin::Unattended, "no recorded run");
        record_run(&task, Origin::Unattended);
        for request in [GoalRequest::Pause, GoalRequest::Resume, GoalRequest::Clear] {
            assert_eq!(goal_request_origin(&task, &request, None), Origin::Unattended);
        }
        assert!(!has_computer_run(&task));
        record_run(&task, Origin::Attended);
        assert_eq!(goal_request_origin(&task, &GoalRequest::Resume, None), Origin::Attended);
        assert_eq!(goal_request_origin(&task, &GoalRequest::Resume, Some(false)), Origin::Unattended);
        forget_session(&task);
    }

    #[test]
    fn a_restore_comes_back_attended_only_as_taken() {
        let (task_a, task_b) = (task(), task());
        let digest = entry_digest("hi", &serde_json::json!([]));
        assert_ne!(digest, entry_digest("hi!", &serde_json::json!([])));
        assert_ne!(digest, entry_digest("hi", &serde_json::json!([{ "path": "/x" }])));
        for (restored_to, restored_digest, unattended) in [(&task_a, digest, false), (&task_b, digest, true), (&task_a, entry_digest("rm -rf", &serde_json::json!([])), true)] {
            let entry = task();
            mark_taken(&entry, &task_a, digest, Origin::Attended);
            assert_eq!(take_back(&entry, restored_to, restored_digest), unattended);
            assert!(take_back(&entry, &task_a, digest), "the record is consumed");
        }
    }

    #[test]
    fn origin_has_no_implicit_constructor() {
        let source: String = include_str!("turn_origin.rs").split_whitespace().collect();
        let at = source.find("pubenumOrigin{").unwrap();
        assert!(!source[source[..at].rfind("#[derive(").unwrap()..at].contains("Default"), "no derived Default");
        for banned in [concat!("implDefault", "forOrigin"), concat!("implFrom<bool>", "forOrigin"), concat!("implstd::default::Default", "forOrigin"), concat!("implstd::convert::From<bool>", "forOrigin")] {
            assert!(!source.contains(banned), "{banned}");
        }
    }

    #[test]
    fn unknown_origins_fail_closed() {
        let task = task();
        assert!(follow_up_unattended(&task) && team_unattended(&task) && take_back(&task, &task, NO_DIGEST), "nothing recorded");
        assert_eq!(send_origin(&task, None, Some(true), None), Origin::Unattended);
        assert_eq!(send_origin(&task, None, None, None), Origin::Unattended, "a send with no flag");
        assert_eq!(send_origin(&task, None, Some(false), Some(false)), Origin::Unattended);
        assert_eq!(send_origin(&task, Some(&task), None, Some(true)), Origin::Unattended, "an entry never handed out");
        assert_eq!(send_origin(&task, Some(""), None, Some(true)), Origin::Unattended);
        assert_eq!(send_origin(&task, None, Some(true), Some(true)), Origin::Unattended, "a follow-up inherits, `attended` can't lift it");
        assert_eq!(send_origin(&task, None, None, Some(true)), Origin::Attended, "the composer's own send");
        assert_eq!(Origin::from_unattended(true), Origin::Unattended);
        assert!(!Origin::Attended.is_unattended());
    }

    #[test]
    fn a_deleted_task_leaves_no_records() {
        let (task, entry, steer) = (task(), task(), task());
        mark_taken(&entry, &task, NO_DIGEST, Origin::Attended);
        steer_sent(&steer, &task);
        record_run(&task, Origin::Attended);
        set_team(&task, Origin::Attended);
        assert_eq!(send_origin(&task, Some(&entry), None, None), Origin::Attended, "an attended entry stays attended");
        assert!(!follow_up_unattended(&task) && !team_unattended(&task));
        forget_session(&task);
        assert!(send_origin(&task, Some(&entry), None, None).is_unattended() && !steer_settled(&steer));
        assert!(follow_up_unattended(&task) && team_unattended(&task), "fails closed again");
    }

    #[test]
    fn a_delivered_entry_is_forgotten() {
        let (task, entry) = (task(), task());
        mark_taken(&entry, &task, NO_DIGEST, Origin::Attended);
        delivered(Some(&entry));
        assert!(send_origin(&task, Some(&entry), None, Some(true)).is_unattended() && take_back(&entry, &task, NO_DIGEST), "gone: fails closed");
        delivered(None);
    }

    #[test]
    fn an_ended_run_never_clears_a_newer_runs_mark() {
        let task = task();
        let old = computer_run(&task, true);
        let newer = computer_run(&task, true);
        drop(old);
        assert!(has_computer_run(&task), "the old run's guard leaves the newer mark");
        drop(newer);
        assert!(!has_computer_run(&task));
        let _plain = computer_run(&task, false);
        assert!(!has_computer_run(&task));
    }

    #[test]
    fn an_attended_message_does_not_upgrade_a_team_with_workers_in_flight() {
        let (lead, worker, later) = (task(), task(), task());
        set_team(&lead, Origin::Unattended);
        keep_workers_unattended(&lead, [worker.as_str()]);
        set_team(&lead, Origin::Attended);
        assert_eq!(team_launch_origin(&lead, &lead), Origin::Attended, "the lead takes the new objective");
        assert_eq!(team_launch_origin(&lead, &worker), Origin::Unattended, "the unattended run's worker stays unattended");
        assert_eq!(team_launch_origin(&lead, &later), Origin::Attended, "a worker dispatched after it is attended");
        keep_workers_unattended(&lead, [later.as_str()]);
        assert_eq!(team_launch_origin(&lead, &later), Origin::Attended, "an attended team pins nothing");
        set_team(&lead, Origin::Unattended);
        assert_eq!(team_launch_origin(&lead, &later), Origin::Unattended);
        forget_session(&worker);
        set_team(&lead, Origin::Attended);
        assert_eq!(team_launch_origin(&lead, &worker), Origin::Attended, "a deleted worker's pin goes");
    }

    #[test]
    fn an_entry_taken_for_another_task_is_unattended() {
        let (task_a, task_b, entry) = (task(), task(), task());
        mark_taken(&entry, &task_a, NO_DIGEST, Origin::Attended);
        assert_eq!(send_origin(&task_b, Some(&entry), None, Some(true)), Origin::Unattended);
        assert_eq!(send_origin(&task_a, Some(&entry), None, None), Origin::Attended);
    }

    #[test]
    fn an_abandoned_steer_settles_nothing() {
        let (task, steer) = (task(), task());
        steer_sent(&steer, &task);
        steer_abandoned(&steer);
        assert!(!steer_settled(&steer));
    }
}
