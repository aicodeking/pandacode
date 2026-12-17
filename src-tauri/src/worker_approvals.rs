//! Team workers resolve ordinary requests without waiting on a person. The lead started the team with the user's
//! authority, so a worker's approvals are granted here and its questions are answered
//! with "decide yourself" (or a sensible choice), before either reaches bots, the tray or
//! the window. Host-required Design approvals and Command Code plan exits remain pending
//! for a human. What cannot be resolved ends the worker's turn with a reason for its lead.
use crate::{architect::Admission, lock_agents, providers::RunInput, remove_pending_request, storage::Store, AgentEvent, RunningAgent};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    time::Duration,
};

/// The answer a worker gets when it asks the user a question.
pub(crate) const NO_USER_ANSWER: &str =
    "No user is available; decide yourself using your best judgment and continue.";
/// Told to a worker whose always-ask tool call was declined, so it asks its lead instead.
const ASK_LEAD: &str = "PandaCode declined this action automatically: team workers cannot run billable or outward-facing tools that always ask for approval. Ask your lead to run it or to decide, then continue with the rest of your work.";
/// Set by the host after it has decided a Design write needs human approval.
pub(crate) const DESIGN_APPROVAL_REQUIRED: &str = "designApprovalRequired";
/// Set solely by the host after verifying a structured provider tool name (e.g. Claude
/// `control_request.request.tool_name`) is a `pandacode_design_*` tool. Never copied from
/// untrusted provider JSON (`providers::event_metadata`).
pub(crate) const VERIFIED_DESIGN_TOOL: &str = "verifiedDesignTool";
const DESIGN_ONLY_LEAD_DECLINE: &str = "Declined: this session runs in Design-only mode (read-only Plan mode) and cannot exit Plan mode, execute commands, perform protected reads, or edit source files. Make design edits through pandacode_design_* tools instead.";
const AUDIT_LIMIT: usize = 300;
/// Starts every transcript note for an automatic stop (held until the stop is confirmed).
const STOPPED_NOTE: &str = "Stopped the team worker";
/// The whole wait for a question, answer and fallback together (`respond_user_input`'s).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);
/// How long the first answer alone may take before the fallback is sent too.
const FIRST_ANSWER_WAIT: Duration = Duration::from_secs(10);

type Registry = Arc<Mutex<HashMap<String, RunningAgent>>>;

/// The run a sink belongs to. A worker request is only ever resolved on, or stops, this run:
/// a newer run registered for the same task is never touched by an older run's request.
#[derive(Clone)]
pub(crate) struct Run {
    pub(crate) id: String,
    /// Weak, so the sink never keeps a finished run's input open.
    pub(crate) input: tokio::sync::mpsc::WeakUnboundedSender<RunInput>,
    pub(crate) stopped: Arc<AtomicBool>,
    pub(crate) approvals: Arc<Mutex<HashSet<String>>>,
    pub(crate) requests: Arc<Mutex<HashMap<String, AgentEvent>>>,
}
impl Run {
    pub(crate) fn of(agent: &RunningAgent) -> Self {
        Self {
            id: agent.run_id.clone(),
            input: agent.input.downgrade(),
            stopped: agent.stopped.clone(),
            approvals: agent.approvals.clone(),
            requests: agent.pending_requests.clone(),
        }
    }

    /// Takes a request off this run's pending lists. Lock order approvals -> pending requests.
    fn clear(&self, request_id: Option<&str>) {
        let Some(request_id) = request_id else { return };
        match (self.approvals.lock(), self.requests.lock()) {
            (Ok(mut approvals), Ok(mut requests)) => remove_pending_request(&mut approvals, Some(&mut requests), request_id),
            _ => eprintln!("PandaCode: could not clear a team worker request {request_id}"),
        }
    }
}

/// Whether this launch is a team worker's: admitted to a team whose lead is another session.
pub(crate) fn is_worker_launch(team: Option<&Admission>, session_id: &str) -> bool {
    team.is_some_and(|admission| admission.parent != session_id)
}

pub(crate) fn resolves_automatically(event: &AgentEvent) -> bool {
    matches!(event.kind.as_str(), "approval" | "input_request")
        && !event.request_id.as_deref().is_some_and(crate::providers::is_plan_exit_approval)
}

#[cfg(test)]
#[test]
fn team_worker_leaves_plan_exit_for_a_human() {
    let mut event = AgentEvent {
        session_id: "worker".into(),
        kind: "approval".into(),
        text: String::new(),
        request_id: Some("ordinary".into()),
        data: None,
        tool: None,
    };
    assert!(resolves_automatically(&event));
    for namespace in ["", "run:"] {
        event.request_id = Some(format!("{namespace}{}id", crate::providers::PLAN_EXIT_APPROVAL_PREFIX));
        assert!(!resolves_automatically(&event));
    }
}

/// Resolves a just-saved approval or question on a worker run. On success the event is
/// rewritten to its cancelled kind (keeping the request text) so nothing shows it as
/// pending; what cannot be resolved stops the run instead, and a request on a run that is gone
/// is cleared. Host-required Design approvals are surfaced to the user (returns false).
/// Lock order: registry -> approvals -> pending requests -> store (as `respond_approval`);
/// the caller must hold none of these.
pub(crate) fn resolve_if_worker(
    worker: bool,
    run: &Run,
    agents: &Registry,
    store: &Arc<Mutex<Store>>,
    event: &mut AgentEvent,
) -> bool {
    // The harness settled a question itself: an answer still in flight no longer stops the turn.
    if worker && event.kind == "input_cancelled" {
        if let Some(request_id) = &event.request_id {
            in_flight(request_id, false);
        }
    }
    if !worker {
        return resolve_if_design_only_lead(run, agents, store, event);
    }
    if !resolves_automatically(event) {
        return false;
    }
    let context = Context { agents: agents.clone(), store: store.clone() };
    let cancelled = if event.kind == "approval" { "approval_cancelled" } else { "input_cancelled" };
    let outcome = match lock_agents(agents) {
        // The registered agent is this run: resolve through it.
        Ok(registry) => match registry.get(&event.session_id).filter(|agent| agent.run_id == run.id) {
            Some(agent) if event.kind == "approval" && event.request_id.is_some() && design_approval_required(event)
                && !agent.plan_mode && !agent.stopped.load(Ordering::SeqCst) => return false,
            Some(agent) => resolve_on(agent, &context, event, cancelled),
            // This run is no longer the registered one (it is ending, or a newer run took the
            // task): stop only this run, never the newer one.
            None => stop_own_run(run, event, cancelled, "the run was no longer registered"),
        },
        Err(_) => stop_own_run(run, event, cancelled, "the agent registry was unavailable"),
    };
    match outcome {
        Ok((kind, note)) => {
            eprintln!("PandaCode: team worker {}: {note}", event.session_id);
            event.text = audit_text(note, &event.text);
            event.kind = kind.into();
            // A stop's note waits for the run's end to confirm the stop ended the run.
            if note.starts_with(STOPPED_NOTE) {
                defer_note(&run.id, &event.session_id, event.text.clone());
            } else {
                record(store, &event.session_id, &event.text);
            }
            true
        }
        Err(error) => {
            // The run is gone: no one could act on the request, so it is cleared, never shown.
            eprintln!("PandaCode: team worker {} request dropped; its run is gone: {error}", event.session_id);
            run.clear(event.request_id.as_deref());
            // The task's status is this run's only while no newer run owns the task.
            let newer = lock_agents(agents).map(|registry| registry.get(&event.session_id).is_some_and(|agent| agent.run_id != run.id)).unwrap_or(true);
            // A run already stopped is ending: its end sets the status.
            if !newer && !run.stopped.load(Ordering::SeqCst) {
                let waiting = run.approvals.lock().map(|approvals| !approvals.is_empty()).unwrap_or(false);
                if let Err(error) = store.lock().map_err(|e| e.to_string()).and_then(|db| db.status(&event.session_id, if waiting { "waiting" } else { "running" })) {
                    eprintln!("PandaCode: could not update team worker {} status: {error}", event.session_id);
                }
            }
            event.text = audit_text("Dropped: the team worker's run is gone", &event.text);
            event.kind = cancelled.into();
            // The task's transcript belongs to a newer run if one took over: only logged then.
            if newer {
                eprintln!("PandaCode: team worker {}: {}", event.session_id, event.text);
            } else {
                record(store, &event.session_id, &event.text);
            }
            true
        }
    }
}

/// Auto-declines non-design provider approvals (including `ExitPlanMode` / Devin `plan_exit`
/// and any write/exec/protected-read approvals) on a Design-only lead so it can never escape
/// read-only Plan mode. Interactive `pandacode_design_*` approvals and user questions
/// (`input_request`) still reach the user normally.
fn resolve_if_design_only_lead(
    run: &Run,
    agents: &Registry,
    store: &Arc<Mutex<Store>>,
    event: &mut AgentEvent,
) -> bool {
    if event.kind != "approval" {
        return false;
    }
    let outcome = match lock_agents(agents) {
        Ok(registry) => match registry
            .get(&event.session_id)
            .filter(|agent| agent.run_id == run.id)
        {
            Some(agent)
                if !agent.stopped.load(Ordering::SeqCst)
                    && (agent.user_plan_mode || !is_design_tool_approval(event))
                    && (agent.design_only_lead
                        || (!agent.team_worker
                            && live_is_design_only_lead(store.as_ref(), &event.session_id))) =>
            {
                decline_design_only_lead(agent, store.as_ref(), event)
            }
            _ => return false,
        },
        Err(_) => return false,
    };
    match outcome {
        Ok((kind, note)) => {
            eprintln!("PandaCode: design-only lead {}: {note}", event.session_id);
            event.text = audit_text(note, &event.text);
            event.kind = kind.into();
            if note.starts_with(STOPPED_NOTE) {
                defer_note(&run.id, &event.session_id, event.text.clone());
            } else {
                record(store, &event.session_id, &event.text);
            }
            true
        }
        Err(error) => {
            eprintln!("PandaCode: could not auto-decline design-only lead {} request: {error}", event.session_id);
            run.clear(event.request_id.as_deref());
            event.text = audit_text("Dropped: design-only lead request could not be declined", &event.text);
            event.kind = "approval_cancelled".into();
            record(store, &event.session_id, &event.text);
            true
        }
    }
}

fn decline_design_only_lead(
    agent: &RunningAgent,
    store: &Mutex<Store>,
    event: &AgentEvent,
) -> Resolution {
    let run = Run::of(agent);
    if event.request_id.is_none() {
        stop_run(&run, event, &format!("a Design-only lead request arrived without an ID ({})", subject(event)))?;
        return Ok(("approval_cancelled", "Stopped the team worker: the request had no ID"));
    }
    let choices = event.data.as_ref().map(|data| &data["museChoices"]).filter(|c| c.is_object());
    let can_deny = choices.is_none_or(|c| c["deny"] == true);
    if can_deny {
        let carried = carries_decline_text(agent, event);
        let reason = DESIGN_ONLY_LEAD_DECLINE;
        if let Some(id) = &carried {
            crate::providers::set_decline_reason(&event.session_id, id, reason);
        }
        if let Err(error) = respond(agent, store, event, false) {
            if let Some(id) = &carried {
                crate::providers::take_decline_reason(&event.session_id, id);
            }
            return Err(error);
        }
        if carried.is_none() && steers_live(store, &event.session_id) {
            tell(agent, &event.session_id, reason);
        }
        return Ok(("approval_cancelled", "Declined automatically (Design-only mode)"));
    }
    stop_run(
        &run,
        event,
        &format!(
            "a Design-only lead requested an approval that could not be declined ({})",
            subject(event)
        ),
    )?;
    Ok(("approval_cancelled", "Stopped the team worker: Design-only mode forbids approving this request"))
}

/// Resolves a request on its live, registered run. Whatever fails ends the worker's turn with the
/// reason; a run the team already stopped just drops the request.
fn resolve_on(agent: &RunningAgent, context: &Context, event: &AgentEvent, cancelled: &'static str) -> Resolution {
    let run = Run::of(agent);
    if let Some(dropped) = dropped_if_stopped(&run, event, cancelled) {
        return dropped;
    }
    if event.request_id.is_none() {
        stop_run(&run, event, &format!("a request arrived without an ID ({})", subject(event)))?;
        return Ok((cancelled, "Stopped the team worker: the request had no ID"));
    }
    let resolved = match event.kind.as_str() {
        "approval" => decide(agent, context, event),
        _ => answer(agent, context.clone(), event),
    };
    resolved.or_else(|error| {
        eprintln!("PandaCode: could not resolve a team worker request: {error}");
        if let Some(dropped) = dropped_if_stopped(&run, event, cancelled) {
            return dropped;
        }
        stop_run(&run, event, &format!("a request could not be resolved automatically ({}: {error})", subject(event)))?;
        Ok((cancelled, "Stopped the team worker: the request could not be resolved"))
    })
}

/// A run already paused, stopped or cancelled: nothing will answer the request, and nothing
/// failed, so it is cleared and dropped.
fn dropped_if_stopped(run: &Run, event: &AgentEvent, cancelled: &'static str) -> Option<Resolution> {
    if !run.stopped.load(Ordering::SeqCst) {
        return None;
    }
    run.clear(event.request_id.as_deref());
    Some(Ok((cancelled, "Dropped: the team worker was already stopped")))
}

/// Stops the sink's own run when the registry cannot be used for it. Fails only when the run is
/// gone (its input is closed); the caller then clears the request instead of surfacing it.
fn stop_own_run(run: &Run, event: &AgentEvent, cancelled: &'static str, why: &str) -> Resolution {
    if let Some(dropped) = dropped_if_stopped(run, event, cancelled) {
        return dropped;
    }
    stop_run(run, event, &format!("a request could not be resolved automatically ({}: {why})", subject(event)))?;
    Ok((cancelled, "Stopped the team worker: the request could not be resolved"))
}

/// The harness could not take a decision made for a worker (no matching choice), so it would wait
/// forever: the worker's run is stopped with the reason. A user's own run ignores it.
pub(crate) fn stop_unanswered(worker: bool, run: &Run, event: &AgentEvent) {
    if !worker || run.stopped.load(Ordering::SeqCst) {
        return;
    }
    let request = format!("{}:{}", run.id, event.request_id.as_deref().unwrap_or_default());
    let shown = AgentEvent { request_id: Some(request), ..event.clone() };
    match stop_run(run, &shown, "the harness could not take the automatic decision on a request") {
        Ok(()) => defer_note(&run.id, &event.session_id, format!("{STOPPED_NOTE}: the harness could not take the automatic decision")),
        Err(error) => eprintln!("PandaCode: could not stop team worker {}: {error}", event.session_id),
    }
}

/// Keeps the automatic decision in the worker's transcript as a note (`system` row), so it
/// can be audited later, not only from the live event and the log.
fn record(store: &Arc<Mutex<Store>>, session_id: &str, text: &str) {
    if let Err(error) = store.lock().map_err(|e| e.to_string()).and_then(|db| db.message(session_id, "system", text).map(|_| ())) {
        eprintln!("PandaCode: could not record a team worker decision: {error}");
    }
}

/// What a run's automatic request handling keeps until it settles (`RUNS`: one cap, one drain in
/// `settle_run`/`forget_run`). Decline reasons and launch prompts are keyed by session instead.
#[derive(Default)]
struct RunState {
    /// Why PandaCode stopped the run (requests it could not resolve), distinct, in order.
    reasons: Vec<String>,
    /// Automatic answers the harness has not settled yet, by full request ID.
    in_flight: Vec<String>,
    /// The run's loop took a stop (it reported `providers::STOPPING_STATUS`).
    stop_taken: bool,
    /// A user or the team stopped the run (`RunningAgent::send(Stop)`), not the automatic stop.
    stopped_by_owner: bool,
    /// The automatic stop's error event and transcript notes (session, text), held until the
    /// run's end confirms the stop ended it (`settle_run`): a run that finished first shows none.
    shown: Vec<AgentEvent>,
    notes: Vec<(String, String)>,
}
impl RunState {
    /// Only an owner's stop mark: nothing a settle would lose by dropping it early.
    fn idle(&self) -> bool {
        self.reasons.is_empty() && self.in_flight.is_empty() && !self.stop_taken && self.shown.is_empty() && self.notes.is_empty()
    }

    fn is_empty(&self) -> bool {
        self.reasons.is_empty() && self.in_flight.is_empty() && !self.stop_taken && !self.stopped_by_owner && self.shown.is_empty() && self.notes.is_empty()
    }
}

/// Most runs the registry keeps; the oldest goes first, so runs that never settle cannot grow it.
const RUNS_MAX: usize = 256;
type Runs = Vec<(String, RunState)>;
static RUNS: Mutex<Runs> = Mutex::new(Vec::new());

fn runs() -> std::sync::MutexGuard<'static, Runs> {
    RUNS.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// A run's state in `runs`, added (dropping the oldest at the cap) when new.
fn run_entry<'a>(runs: &'a mut Runs, run_id: &str) -> &'a mut RunState {
    let index = match runs.iter().position(|(id, _)| id == run_id) {
        Some(index) => index,
        None => {
            // At the cap the oldest idle mark goes (an owner's stop with nothing else kept). A
            // run holding a reason, an answer in flight, a taken stop or a deferred stop trace is
            // never dropped: the registry then grows past the cap until those runs settle.
            if runs.len() >= RUNS_MAX {
                if let Some(idle) = runs.iter().position(|(_, state)| state.idle()) {
                    runs.remove(idle);
                }
            }
            runs.push((run_id.to_owned(), RunState::default()));
            runs.len() - 1
        }
    };
    &mut runs[index].1
}

/// Updates a run's state; a state left empty is removed.
fn with_run<R>(run_id: &str, update: impl FnOnce(&mut RunState) -> R) -> R {
    update_run(&mut runs(), run_id, update)
}

/// `with_run` on a given registry. An unknown run is added only when the update leaves it
/// non-empty, so a lookup never evicts another run's mark at the cap.
fn update_run<R>(runs: &mut Runs, run_id: &str, update: impl FnOnce(&mut RunState) -> R) -> R {
    if !runs.iter().any(|(id, _)| id == run_id) {
        let mut state = RunState::default();
        let result = update(&mut state);
        if !state.is_empty() {
            *run_entry(runs, run_id) = state;
        }
        return result;
    }
    let result = update(run_entry(runs, run_id));
    runs.retain(|(id, state)| id != run_id || !state.is_empty());
    result
}

/// Whether the registry keeps anything for the run (tests).
#[cfg(test)]
pub(crate) fn has_run(run_id: &str) -> bool {
    runs().iter().any(|(id, _)| id == run_id)
}

/// Removes a run's state and returns it.
fn take_run(run_id: &str) -> RunState {
    let mut runs = runs();
    runs.iter().position(|(id, _)| id == run_id).map(|index| runs.remove(index).1).unwrap_or_default()
}

/// The run a full request ID (`<run>:<harness id>`) belongs to.
fn run_of(request_id: &str) -> &str {
    request_id.split_once(':').map_or(request_id, |(run, _)| run)
}

fn in_flight(request_id: &str, add: bool) {
    with_run(run_of(request_id), |state| {
        state.in_flight.retain(|id| id != request_id);
        if add {
            state.in_flight.push(request_id.to_owned());
        }
    });
}

fn is_in_flight(request_id: &str) -> bool {
    let run = run_of(request_id);
    runs().iter().any(|(id, state)| id == run && state.in_flight.iter().any(|flying| flying == request_id))
}

/// Records why PandaCode stopped a run, for the lead to see at its end.
fn record_reason(run_id: &str, reason: &str) {
    with_run(run_id, |state| {
        if !state.reasons.iter().any(|known| known == reason) {
            state.reasons.push(reason.to_owned());
        }
    });
}

fn joined(reasons: Vec<String>) -> Option<String> {
    (!reasons.is_empty()).then(|| reasons.join(" "))
}

/// The reason this run was stopped for an unresolvable request, taken once at its end so the
/// lead sees it as the worker's failure. Every reason recorded for the run is drained; several
/// distinct ones are joined in the order they happened.
#[cfg(test)]
pub(crate) fn take_unresolved(run_id: &str) -> Option<String> {
    joined(with_run(run_id, |state| std::mem::take(&mut state.reasons)))
}

/// Forgets everything kept for a run when it ends without settling (a cloud run left
/// re-attachable at shutdown), so the registry never keeps it.
pub(crate) fn forget_run(run_id: &str) {
    take_run(run_id);
}

pub(crate) fn stopped_by_owner(run_id: &str) {
    with_run(run_id, |state| state.stopped_by_owner = true);
}

/// The run's loop took a stop: an automatic stop really ended its turn.
pub(crate) fn stop_taken(run_id: &str) {
    with_run(run_id, |state| state.stop_taken = true);
}

/// The pooled run moved to another account: what the old account left open is settled without a
/// stop. Any run, a user's too; returns the cancel events that drop the stale cards.
pub(crate) fn account_switched(run: &Run, session_id: &str) -> Vec<AgentEvent> {
    // A worker's question is never in the pending payload list (it is resolved at once), so its
    // automatic answer in flight is what marks it a question.
    let answering = with_run(&run.id, |state| std::mem::take(&mut state.in_flight));
    // Lock order approvals -> pending requests.
    let (Ok(mut approvals), Ok(mut requests)) = (run.approvals.lock(), run.requests.lock()) else { return Vec::new() };
    let cancelled = approvals
        .drain()
        .map(|request_id| {
            let question = answering.contains(&request_id) || requests.get(&request_id).is_some_and(|request| request.kind == "input_request");
            AgentEvent {
                session_id: session_id.to_owned(),
                kind: if question { "input_cancelled" } else { "approval_cancelled" }.into(),
                text: String::new(),
                request_id: Some(request_id),
                data: None,
                tool: None,
            }
        })
        .collect();
    requests.clear();
    cancelled
}

/// Settles a run's automatic stop at its end and forgets its state. The reason stands only if the
/// run's loop took the stop and no user or team stop raced it.
pub(crate) fn settle_run(run_id: &str, was_stopped: bool) -> Settled {
    let state = take_run(run_id);
    let (reason, stopped) = match joined(state.reasons) {
        // The user or the team stopped the run too: their stop is what ended it.
        Some(_) if state.stopped_by_owner => (None, was_stopped),
        // The run ended before its loop took the automatic stop: the harness finished the turn,
        // or failed on its own (a crash), whose error then stands, for health and failover.
        Some(_) if !state.stop_taken => (None, false),
        reason => (reason, was_stopped),
    };
    // The stop's error event and notes appear only when the automatic stop ended the run.
    let confirmed = reason.is_some();
    Settled {
        reason,
        stopped,
        notes: if confirmed { state.notes } else { Vec::new() },
        shown: if confirmed { state.shown } else { Vec::new() },
    }
}

/// A run's settled automatic stop (`settle_run`).
#[derive(Debug, Default)]
pub(crate) struct Settled {
    /// Why PandaCode stopped the run, when that stop is what ended it.
    pub(crate) reason: Option<String>,
    /// Whether the run counts as stopped.
    pub(crate) stopped: bool,
    /// Transcript notes (session, text) for the run's end to record.
    pub(crate) notes: Vec<(String, String)>,
    /// Error events for the run's end to show.
    pub(crate) shown: Vec<AgentEvent>,
}

/// Holds a stop's transcript note until the run's end confirms the stop.
fn defer_note(run_id: &str, session_id: &str, text: String) {
    with_run(run_id, |state| state.notes.push((session_id.to_owned(), text)));
}

type Resolution = crate::Result<(&'static str, &'static str)>;

fn audit_text(note: &str, original: &str) -> String {
    let original: String = original.chars().take(AUDIT_LIMIT).collect();
    format!("{note}: {original}")
}

/// Approves, or declines what a worker may not run or the harness cannot approve. With no
/// usable choice at all the worker's turn ends, so it never waits.
fn decide(agent: &RunningAgent, context: &Context, event: &AgentEvent) -> Resolution {
    let choices = event.data.as_ref().map(|data| &data["museChoices"]).filter(|c| c.is_object());
    let (can_approve, can_deny) = choices.map_or((true, true), |c| (c["approve"] == true, c["deny"] == true));
    let store = context.store.as_ref();
    if always_asks(event) && can_deny {
        // Where the decline carries text back to the model, it says what to do; elsewhere the
        // live turn is told instead.
        let carried = carries_decline_text(agent, event);
        if let Some(id) = &carried {
            crate::providers::set_decline_reason(&event.session_id, id, &decline_reason(event));
        }
        if let Err(error) = respond(agent, store, event, false) {
            if let Some(id) = &carried {
                crate::providers::take_decline_reason(&event.session_id, id);
            }
            return Err(error);
        }
        // Elsewhere the live turn is told, only on a harness that takes it mid-turn: one that
        // would queue it as a new turn gets nothing (the decline alone suffices).
        if carried.is_none() && steers_live(store, &event.session_id) {
            tell(agent, &event.session_id, ASK_LEAD);
        }
        return Ok(("approval_cancelled", "Declined automatically for a team worker (ask the lead)"));
    }
    // Approving would grant a lasting permission (an ACP request offering only `allow_always`),
    // which outlives the worker's task: declined, or the turn ends when no reject is offered.
    if let Some(data) = event.data.as_ref().filter(|data| data[crate::providers::LASTING_ONLY] == true) {
        if data[crate::providers::LASTING_DECLINABLE] == true {
            respond(agent, store, event, false)?;
            return Ok(("approval_cancelled", "Declined automatically for a team worker (only a lasting permission was offered)"));
        }
        stop_run(&Run::of(agent), event, &format!("an approval offered only a lasting permission ({})", subject(event)))?;
        return Ok(("approval_cancelled", "Stopped the team worker: only a lasting permission was offered"));
    }
    if always_asks(event) || (!can_approve && !can_deny) {
        stop_run(&Run::of(agent), event, &format!("an approval could not be resolved automatically ({})", subject(event)))?;
        return Ok(("approval_cancelled", "Stopped the team worker: no automatic choice"));
    }
    // Plan-mode workers (read-only, Critique, Council, pre-implementation Design Mode, or
    // Design-only) must never receive automatic approvals for mode switches, protected reads,
    // commands, or writes.
    if is_plan_mode(agent, store, &event.session_id) {
        if can_deny {
            let carried = carries_decline_text(agent, event);
            let reason = plan_mode_decline_reason(agent);
            if let Some(id) = &carried {
                crate::providers::set_decline_reason(&event.session_id, id, reason);
            }
            if let Err(error) = respond(agent, store, event, false) {
                if let Some(id) = &carried {
                    crate::providers::take_decline_reason(&event.session_id, id);
                }
                return Err(error);
            }
            if carried.is_none() && steers_live(store, &event.session_id) {
                tell(agent, &event.session_id, reason);
            }
            return Ok(("approval_cancelled", "Declined automatically for a team worker (Plan mode)"));
        }
        stop_run(
            &Run::of(agent),
            event,
            &format!(
                "a Plan-mode worker requested an approval that could not be declined ({})",
                subject(event)
            ),
        )?;
        return Ok(("approval_cancelled", "Stopped the team worker: Plan mode forbids approving this request"));
    }
    if !can_approve {
        respond(agent, store, event, false)?;
        return Ok(("approval_cancelled", "Declined automatically for a team worker (no approve choice offered)"));
    }
    respond(agent, store, event, true)?;
    Ok(("approval_cancelled", "Approved automatically for a team worker"))
}

fn is_plan_mode(agent: &RunningAgent, store: &Mutex<Store>, session_id: &str) -> bool {
    agent.plan_mode
        || store
            .lock()
            .ok()
            .and_then(|db| db.session(session_id).ok())
            .is_some_and(|session| session.mode == "plan")
}

fn live_is_design_only_lead(store: &Mutex<Store>, session_id: &str) -> bool {
    match store.lock() {
        Ok(db) => crate::is_design_only_lead_fail_closed(&db, session_id),
        Err(_) => true,
    }
}

fn plan_mode_decline_reason(agent: &RunningAgent) -> &'static str {
    if agent.sandboxed_design_worker {
        "Declined: this worker runs in read-only Plan mode and cannot switch modes, execute commands, perform protected reads, or edit source files. Make design edits through pandacode_design_* tools instead."
    } else if agent.design_only_lead {
        DESIGN_ONLY_LEAD_DECLINE
    } else {
        "Declined: this worker runs in read-only Plan mode and cannot switch modes, execute commands, perform protected reads, or edit source files."
    }
}

fn steers_live(store: &Mutex<Store>, session_id: &str) -> bool {
    store.lock().ok().and_then(|db| db.session(session_id).ok()).is_some_and(|session| crate::providers::steers_live(&session.provider))
}

fn respond(agent: &RunningAgent, store: &Mutex<Store>, event: &AgentEvent, approved: bool) -> crate::Result<()> {
    let request_id = event.request_id.clone().ok_or("Approval request ID is missing.")?;
    agent.respond_approval(store, &event.session_id, request_id, approved)
}

/// Steers the guidance into the live turn when the decline carries no text (`carries_decline_text`);
/// a stopped run gets nothing, so no extra turn starts.
fn tell(agent: &RunningAgent, session_id: &str, text: &str) {
    if agent.stopped.load(Ordering::SeqCst) {
        return;
    }
    let (reply, _accepted) = tokio::sync::oneshot::channel();
    let steer = RunInput::Steer { id: uuid::Uuid::new_v4().to_string(), text: text.into(), reply };
    if agent.send(steer).is_err() {
        eprintln!("PandaCode: could not tell team worker {session_id} to ask its lead");
    }
}

/// The request's first line, bounded, to name it in a stop reason.
fn subject(event: &AgentEvent) -> String {
    event.text.lines().next().unwrap_or_default().chars().take(120).collect()
}

/// Ends the run's turn (as `RunningAgent::send(Stop)` does) with a reason the lead sees.
fn stop_run(run: &Run, event: &AgentEvent, why: &str) -> crate::Result<()> {
    let reason = format!("Stopped: {why}; reassign the work or do it yourself.");
    eprintln!("PandaCode: team worker {}: {reason}", event.session_id);
    // Marked first, as `RunningAgent::send(Stop)` does, so the run's end reads it as stopped;
    // undone if the stop cannot be delivered.
    let was_stopped = run.stopped.swap(true, Ordering::SeqCst);
    let sent = run.input.upgrade().is_some_and(|input| input.send(RunInput::Stop).is_ok());
    if !sent {
        run.stopped.store(was_stopped, Ordering::SeqCst);
        return Err("Agent has stopped.".into());
    }
    // After the send, so a failed send leaves no reason; safe, as the run settles only after its
    // loop returned and this sink call finished.
    record_reason(&run.id, &reason);
    // Nothing answers this request now: tray and remote snapshots must not list it as pending.
    // Lock order: the caller holds the registry; approvals -> pending requests.
    run.clear(event.request_id.as_deref());
    let mut shown = event.clone();
    (shown.kind, shown.text, shown.request_id, shown.data, shown.tool) = ("error".into(), reason, None, None, None);
    // Shown by the run's end once it confirms this stop ended the run (`settle_run`).
    with_run(&run.id, |state| state.shown.push(shown));
    Ok(())
}

/// Tools that ask on every call even in full access (`cloud::deploy::ALWAYS_ASK`), matched
/// by exact tool name: the `Allow <tool>?` request line (MCP-prefixed names included), the
/// request's tool field, or its tool activity. Never a substring of a command line.
fn always_asks(event: &AgentEvent) -> bool {
    always_ask_tool(event).is_some()
}

/// The always-ask tool this request is for, by its PandaCode name. The label is either
/// `Allow <tool>?` (PandaCode's tool host, Codex host tools), the bare tool name, MCP prefix
/// included (Claude's permission prompt), or `<server>__<tool>: <input>` (Cline's permission
/// title); a tool activity on the event counts too. Event data carries no tool arguments
/// (`event_metadata` keeps only a few scalar keys). Fixtures: `worker_approvals/tests.rs`.
pub(crate) fn always_ask_tool(event: &AgentEvent) -> Option<&'static str> {
    approval_tool_names(event).find_map(|name| {
        crate::cloud::deploy::ALWAYS_ASK
            .iter()
            .find(|tool| name == **tool || name.strip_suffix(**tool).is_some_and(|prefix| prefix.ends_with("__")))
            .copied()
    })
}

/// MCP prompts carry the host's exact tool label rather than metadata. Missing arguments
/// must not turn a Design-system write (or a future Design action) into an automatic grant.
pub(crate) fn design_approval_required(event: &AgentEvent) -> bool {
    if event.data.as_ref().is_some_and(|data| data[DESIGN_APPROVAL_REQUIRED] == true) {
        return true;
    }
    design_tool_name(event).is_some_and(|name| {
        crate::design::requires_approval(name.rsplit("__").next().unwrap_or(name), &Value::Null)
    })
}

/// Exact allowlist of real PandaCode Design tools (`design::tools::catalog()` plus Bambooed's
/// `pandacode_design_generate`, listed only while Bambooed is connected).
pub(crate) const DESIGN_TOOL_NAMES: &[&str] = &[
    "pandacode_design_list",
    "pandacode_design_system",
    "pandacode_design_write",
    "pandacode_design_generate",
    "pandacode_design_patch",
    "pandacode_design_inspect",
    "pandacode_design_screenshot",
    "pandacode_design_comments",
    "pandacode_design_resolve",
];

/// Whether `name` is an exact bare PandaCode Design tool name.
pub(crate) fn is_bare_design_tool_name(name: &str) -> bool {
    DESIGN_TOOL_NAMES.contains(&name)
}

/// Whether this approval event is for a genuine PandaCode Design tool verified by the host:
/// host-marked `designApprovalRequired` (`mcp_host.rs` / `host_tools.rs`) or host-marked
/// `verifiedDesignTool` (`providers.rs`, `mcp_host.rs`, `host_tools.rs`).
/// Never falls back to untrusted `event.text` or unverified `event.tool.name`, so third-party
/// MCP servers, multiline Bash commands, ACP `toolCall.title`, and Pi `confirm` titles can
/// never spoof a Design tool approval.
pub(crate) fn is_design_tool_approval(event: &AgentEvent) -> bool {
    if is_codex_non_design_approval(event) {
        return false;
    }
    event.data.as_ref().is_some_and(|data| {
        data[DESIGN_APPROVAL_REQUIRED] == true || data[VERIFIED_DESIGN_TOOL] == true
    })
}

fn is_codex_non_design_approval(event: &AgentEvent) -> bool {
    event.data.as_ref().and_then(|data| data["method"].as_str()).is_some_and(|method| {
        matches!(
            method,
            "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "item/permissions/requestApproval"
        )
    })
}

/// Conservative label check used solely by `design_approval_required` to keep a team worker
/// or bot from silently auto-approving anything that looks like a mutating design tool.
/// Never used to grant permission (e.g. `is_design_tool_approval`).
fn looks_like_design_approval_label(name: &str) -> bool {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || !name.split("__").all(|segment| !segment.is_empty())
    {
        return false;
    }
    let bare = name.rsplit("__").next().unwrap_or(name);
    bare.strip_prefix("pandacode_design_").is_some_and(|suffix| !suffix.is_empty())
}

fn design_tool_name(event: &AgentEvent) -> Option<&str> {
    if is_codex_non_design_approval(event) {
        return None;
    }
    if let Some(tool) = event.tool.as_ref() {
        return looks_like_design_approval_label(&tool.name).then_some(tool.name.as_str());
    }
    text_approval_tool_names(event).find(|name| looks_like_design_approval_label(name))
}

/// Exact PandaCode Design tool name check: either the bare allowlisted name or the exact
/// `mcp__pandacode_architect__<tool>` host-MCP form. Never accepts wildcards or third-party
/// `mcp__<other>__` prefixes.
#[cfg(test)]
pub(crate) fn is_design_tool_name(name: &str) -> bool {
    is_bare_design_tool_name(name)
        || name
            .strip_prefix("mcp__pandacode_architect__")
            .is_some_and(is_bare_design_tool_name)
}

fn text_approval_tool_names(event: &AgentEvent) -> impl Iterator<Item = &str> {
    let line = event.text.lines().next().unwrap_or_default().trim();
    [
        line.strip_prefix("Allow ").and_then(|rest| rest.strip_suffix('?')),
        Some(line),
        line.split_once(':').map(|(name, _)| name).filter(|name| name.contains("__")),
    ]
    .into_iter()
    .flatten()
}

fn approval_tool_names(event: &AgentEvent) -> impl Iterator<Item = &str> {
    text_approval_tool_names(event).chain(event.tool.as_ref().map(|tool| tool.name.as_str()))
}

/// What the model reads when a team worker's always-ask tool is declined for it.
fn decline_reason(event: &AgentEvent) -> String {
    ask_lead_reason(always_ask_tool(event).unwrap_or("this tool"))
}

/// The decline a team worker reads for an always-ask tool, from the approval path or the host.
pub(crate) fn ask_lead_reason(tool: &str) -> String {
    format!("Declined: team workers cannot run {tool}; ask your lead to run it or decide, then continue with the rest of your work.")
}

/// The harness's approval ID when this approval's decline returns text to the model: PandaCode's
/// MCP tool host (`mcp-approval:` IDs), Codex host tools (`item/tool/call`) and Claude's
/// permission control (`control_request`). Other harnesses decline without text.
fn carries_decline_text(agent: &RunningAgent, event: &AgentEvent) -> Option<String> {
    let id = original_id(agent, event).ok()?;
    let data = event.data.as_ref();
    let carried = id.starts_with("mcp-approval:")
        || data.is_some_and(|data| data["method"] == "item/tool/call" || data["type"] == "control_request");
    carried.then_some(id)
}

/// What a worker request needs after the sink returns.
#[derive(Clone)]
struct Context {
    agents: Registry,
    store: Arc<Mutex<Store>>,
}

/// Sends the answer, then the cancel if the answer is refused or slow, and clears the
/// pending request once the harness takes either, as `respond_user_input` does. If the
/// question is still pending when the wait ends, the worker's turn is stopped.
fn answer(agent: &RunningAgent, context: Context, event: &AgentEvent) -> Resolution {
    let request_id = original_id(agent, event)?;
    let data = event.data.clone().unwrap_or(Value::Null);
    let answerer = Answerer { watched: event.request_id.clone(), ..Answerer::of(agent) };
    let first = answerer.send(&request_id, preferred_response(&data))?;
    let pending = Pending { context, run_id: agent.run_id.clone(), original: event.clone() };
    in_flight(pending.request_id(), true);
    pending.hide(agent);
    tauri::async_runtime::spawn(async move {
        let session = pending.original.session_id.clone();
        let between_accounts = move || crate::providers::switching_accounts(&session);
        if settle(first, &answerer, &request_id, &data, &between_accounts).await || !pending.still_pending() {
            pending.clear();
        } else {
            pending.stop();
        }
    });
    Ok(("input_cancelled", "Answered automatically for a team worker"))
}

type Accepted = tokio::sync::oneshot::Receiver<crate::Result<()>>;

/// Whether the harness took the answer or the fallback within one `ANSWER_TIMEOUT`. A
/// first answer acknowledged late, after the fallback was sent, still counts.
async fn settle(first: Accepted, input: &Answerer, request_id: &str, data: &Value, unreachable: &(dyn Fn() -> bool + Sync)) -> bool {
    settle_within(first, input, request_id, data, FIRST_ANSWER_WAIT, ANSWER_TIMEOUT, unreachable).await
}

/// Most extra time a question may wait while its pooled run changes accounts.
const SWITCH_ALLOWANCE: Duration = Duration::from_secs(120);
const SWITCH_POLL: Duration = Duration::from_millis(100);

/// A timeout while the run cannot take input (`unreachable`: a pooled run changing accounts,
/// which holds the answer until the next account starts) is not final: the wait goes on until
/// the account is ready, then allows `grace`, never past `cap`. Returns the new deadline, or
/// `None` when the timeout stands.
async fn extend_while_unreachable(unreachable: &(dyn Fn() -> bool + Sync), grace: Duration, cap: tokio::time::Instant) -> Option<tokio::time::Instant> {
    if !unreachable() {
        return None;
    }
    while unreachable() && tokio::time::Instant::now() < cap {
        tokio::time::sleep(SWITCH_POLL).await;
    }
    let now = tokio::time::Instant::now();
    (now < cap).then(|| (now + grace).min(cap))
}

async fn settle_within(
    first: Accepted,
    input: &Answerer,
    request_id: &str,
    data: &Value,
    first_wait: Duration,
    total: Duration,
    unreachable: &(dyn Fn() -> bool + Sync),
) -> bool {
    let started = tokio::time::Instant::now();
    let cap = started + total + SWITCH_ALLOWANCE;
    let mut deadline = started + total;
    let mut first = Some(first);
    let mut first_deadline = started + first_wait;
    let first_reply = loop {
        match tokio::time::timeout_at(first_deadline, first.as_mut().unwrap()).await {
            Ok(reply) => break Some(reply),
            Err(_) => match extend_while_unreachable(unreachable, first_wait, cap).await {
                Some(later) => {
                    first_deadline = later;
                    deadline = deadline.max(later + (total - first_wait.min(total)));
                }
                None => break None,
            },
        }
    };
    match first_reply {
        Some(Ok(Ok(()))) => return true,
        Some(_) => first = None,
        None => {}
    }
    let mut second = input.send_fallback(request_id, fallback_response(data)).ok();
    while first.is_some() || second.is_some() {
        let next = tokio::time::timeout_at(deadline, async {
            tokio::select! {
                taken = async { first.as_mut().unwrap().await }, if first.is_some() => (true, taken),
                taken = async { second.as_mut().unwrap().await }, if second.is_some() => (false, taken),
            }
        })
        .await;
        match next {
            Err(_) => match extend_while_unreachable(unreachable, first_wait, cap).await {
                Some(later) => deadline = later,
                None => return false,
            },
            Ok((_, Ok(Ok(())))) => return true,
            Ok((true, _)) => first = None,
            Ok((false, _)) => second = None,
        }
    }
    false
}

/// Sends a worker's automatic answers as `RunningAgent::send` does, restarting the team
/// watchdog's silence clock with each one.
struct Answerer {
    /// Weak, as `Run`'s: a pending answer never keeps a finished run's input open.
    input: tokio::sync::mpsc::WeakUnboundedSender<RunInput>,
    last_event: Arc<std::sync::atomic::AtomicI64>,
    /// The question's full request ID: its fallback goes only while the answer is still in flight.
    watched: Option<String>,
}
impl Answerer {
    fn of(agent: &RunningAgent) -> Self {
        Self { input: agent.input.downgrade(), last_event: agent.last_event.clone(), watched: None }
    }

    /// The fallback, unless the question was settled meanwhile (never sent to a new account).
    fn send_fallback(&self, request_id: &str, response: Value) -> crate::Result<Accepted> {
        if self.watched.as_deref().is_some_and(|watched| !is_in_flight(watched)) {
            return Err("The question was settled.".into());
        }
        self.send(request_id, response)
    }

    fn send(&self, request_id: &str, response: Value) -> crate::Result<Accepted> {
        let (reply, accepted) = tokio::sync::oneshot::channel();
        self.last_event.store(crate::storage::now(), Ordering::SeqCst);
        self.input
            .upgrade()
            .ok_or("Agent has stopped.")?
            .send(RunInput::UserInput { request_id: request_id.into(), response, reply: Some(reply) })
            .map_err(|_| "Agent has stopped.".to_string())?;
        Ok(accepted)
    }
}

/// A worker question awaiting the harness's acknowledgement.
struct Pending {
    context: Context,
    run_id: String,
    original: AgentEvent,
}
impl Pending {
    /// Runs `action` on this launch's run while it is still registered and not stopped,
    /// mirroring `respond_user_input`, so a finished worker is never touched.
    fn with_live<T>(&self, action: impl FnOnce(&RunningAgent) -> crate::Result<T>) -> crate::Result<Option<T>> {
        let registry = lock_agents(&self.context.agents).map_err(|e| e.to_string())?;
        let live = registry
            .get(&self.original.session_id)
            .filter(|agent| agent.run_id == self.run_id && !agent.stopped.load(Ordering::SeqCst));
        live.map(action).transpose()
    }

    fn request_id(&self) -> &str {
        self.original.request_id.as_deref().unwrap_or_default()
    }

    /// Whether the harness has not resolved the question by any route (its own
    /// `input_cancelled` also settles it) while this run is live.
    fn still_pending(&self) -> bool {
        is_in_flight(self.request_id()) && self.with_live(|_| Ok(())).is_ok_and(|live| live.is_some())
    }

    /// Takes the question off the pending lists while its answer is in flight, so the tray and
    /// remote snapshots never list it, and the worker reads as running again. The caller holds
    /// the registry; lock order approvals -> pending requests -> store.
    fn hide(&self, agent: &RunningAgent) {
        let result = (|| {
            let mut approvals = agent.approvals.lock().map_err(|e| e.to_string())?;
            let mut requests = agent.pending_requests.lock().map_err(|e| e.to_string())?;
            remove_pending_request(&mut approvals, Some(&mut requests), self.request_id());
            let status = if approvals.is_empty() { "running" } else { "waiting" };
            self.context.store.lock().map_err(|e| e.to_string())?.status(&self.original.session_id, status)
        })();
        if let Err(error) = result {
            eprintln!("PandaCode: could not hide team worker {} question: {error}", self.original.session_id);
        }
    }

    /// Lock order registry -> approvals -> pending requests -> store.
    fn clear(&self) {
        in_flight(self.request_id(), false);
        let result = self.with_live(|agent| {
            let mut approvals = agent.approvals.lock().map_err(|e| e.to_string())?;
            let mut requests = agent.pending_requests.lock().map_err(|e| e.to_string())?;
            remove_pending_request(&mut approvals, Some(&mut requests), self.request_id());
            let status = if approvals.is_empty() { "running" } else { "waiting" };
            self.context.store.lock().map_err(|e| e.to_string())?.status(&self.original.session_id, status)
        });
        if let Err(error) = result {
            eprintln!("PandaCode: could not clear team worker {} question: {error}", self.original.session_id);
        }
    }

    /// Neither answer was taken and the question is still open: end the worker's turn.
    fn stop(&self) {
        in_flight(self.request_id(), false);
        let why = format!("a question could not be answered automatically ({})", subject(&self.original));
        match self.with_live(|agent| stop_run(&Run::of(agent), &self.original, &why)) {
            Ok(Some(())) => defer_note(&self.run_id, &self.original.session_id, audit_text(&format!("{STOPPED_NOTE}: no answer was taken"), &self.original.text)),
            Ok(None) => {}
            Err(error) => eprintln!("PandaCode: could not stop team worker {}: {error}", self.original.session_id),
        }
    }
}

fn original_id(agent: &RunningAgent, event: &AgentEvent) -> crate::Result<String> {
    event
        .request_id
        .as_deref()
        .and_then(|id| id.strip_prefix(&format!("{}:", agent.run_id)))
        .map(str::to_owned)
        .ok_or_else(|| "This question belongs to an earlier run.".into())
}

mod answers;
use answers::{fallback_response, preferred_response};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod design_approval_tests {
    use super::*;

    #[test]
    fn only_design_approval_tool_names_or_the_host_marker_require_a_human() {
        let event = |text: &str| AgentEvent {
            session_id: "worker".into(), kind: "approval".into(), text: text.into(),
            request_id: None, data: None, tool: None,
        };
        for text in ["Allow pandacode_design_list?", "Allow pandacode_design_inspect?", "Run grep pandacode_design_write src", "Allow pandacode_cloud_cli?"] {
            assert!(!design_approval_required(&event(text)), "{text}");
        }
        for text in ["Allow mcp__pandacode__pandacode_design_patch?", "pandacode_design_resolve", "pandacode__pandacode_design_system: extract"] {
            assert!(design_approval_required(&event(text)), "{text}");
        }
    }

    #[test]
    fn design_host_approvals_remain_pending_for_a_human_on_team_workers() {
        let store = Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap()));
        let (input, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let agent = RunningAgent::new(input, Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let run = Run::of(&agent);
        let agents = Arc::new(Mutex::new(HashMap::from([("worker".into(), agent)])));
        for name in ["pandacode_design_write", "pandacode_design_patch", "pandacode_design_resolve", "pandacode_design_system", "pandacode_design_future", "opaque_host_label"] {
            for prefix in ["", "mcp__pandacode__"] {
                let mut event = AgentEvent {
                    session_id: "worker".into(), kind: "approval".into(),
                    text: format!("Allow {prefix}{name}?\n{{}}"),
                    request_id: Some(format!("{}:held", run.id)),
                    data: (name == "opaque_host_label").then(|| serde_json::json!({"designApprovalRequired":true})), tool: None,
                };
                run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
                assert!(!resolve_if_worker(true, &run, &agents, &store, &mut event), "{name}");
                assert_eq!(event.kind, "approval");
                assert!(receiver.try_recv().is_err(), "no automatic response or stop");
                assert!(run.approvals.lock().unwrap().contains(event.request_id.as_ref().unwrap()));
            }
        }
    }

    #[test]
    fn plan_mode_workers_decline_devin_plan_exit_claude_writes_and_protected_reads_and_stop_when_undeclinable() {
        let root = std::env::temp_dir().join(format!("pandacode-plan-approvals-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let plan_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "plan").unwrap().id;
        let full_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "full").unwrap().id;
        let devin_sid = store.lock().unwrap().create_session(&project.id, "devin", "default", "plan").unwrap().id;

        // 1. Devin exit_plan_mode on a plan_mode worker is declined, never approved.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut agent = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        agent.plan_mode = true;
        let run = Run::of(&agent);
        let agents = Arc::new(Mutex::new(HashMap::from([(devin_sid.clone(), agent)])));
        let mut devin_exit = AgentEvent {
            session_id: devin_sid.clone(),
            kind: "approval".into(),
            text: "Implement this plan? Devin switches to Code mode and applies edits.".into(),
            request_id: Some(format!("{}:exit-1", run.id)),
            data: None,
            tool: None,
        };
        run.approvals.lock().unwrap().insert(devin_exit.request_id.clone().unwrap());
        assert!(resolve_if_worker(true, &run, &agents, &store, &mut devin_exit));
        assert_eq!(devin_exit.kind, "approval_cancelled");
        match rx.try_recv().unwrap() {
            RunInput::Approval { request_id, approved } => {
                assert_eq!(request_id, "exit-1");
                assert!(!approved, "Devin plan exit must be declined in Plan mode");
            }
            _ => panic!("expected declined approval"),
        }

        // 2. Claude protected read / write tool approval on a plan_mode worker is declined with
        // decline text (and mentions pandacode_design_* when sandboxed_design_worker is true).
        for sandboxed in [false, true] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let mut agent = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
            agent.plan_mode = true;
            agent.sandboxed_design_worker = sandboxed;
            let run = Run::of(&agent);
            let agents = Arc::new(Mutex::new(HashMap::from([(plan_sid.clone(), agent)])));
            for (req_id, text) in [("read-1", "Read .env"), ("write-1", "Edit src/app.ts"), ("exit-2", "ExitPlanMode")] {
                let mut event = AgentEvent {
                    session_id: plan_sid.clone(),
                    kind: "approval".into(),
                    text: text.into(),
                    request_id: Some(format!("{}:{req_id}", run.id)),
                    data: Some(serde_json::json!({"type": "control_request"})),
                    tool: None,
                };
                run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
                assert!(resolve_if_worker(true, &run, &agents, &store, &mut event));
                assert_eq!(event.kind, "approval_cancelled");
                match rx.try_recv().unwrap() {
                    RunInput::Approval { request_id, approved } => {
                        assert_eq!(request_id, req_id);
                        assert!(!approved, "{text} must be declined in Plan mode");
                    }
                    _ => panic!("expected declined approval"),
                }
                let reason = crate::providers::take_decline_reason(&plan_sid, req_id)
                    .expect("control_request decline should attach decline reason");
                assert!(reason.contains("read-only Plan mode"), "{reason}");
                assert_eq!(reason.contains("pandacode_design_*"), sandboxed, "{reason}");
            }
        }

        // 3. Defense-in-depth: even if agent.plan_mode were false, a stored "plan" session mode declines.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let agent = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        let run = Run::of(&agent);
        let agents = Arc::new(Mutex::new(HashMap::from([(plan_sid.clone(), agent)])));
        let mut stored_plan = AgentEvent {
            session_id: plan_sid.clone(),
            kind: "approval".into(),
            text: "Bash: rm -rf /tmp/foo".into(),
            request_id: Some(format!("{}:bash-1", run.id)),
            data: None,
            tool: None,
        };
        run.approvals.lock().unwrap().insert(stored_plan.request_id.clone().unwrap());
        assert!(resolve_if_worker(true, &run, &agents, &store, &mut stored_plan));
        match rx.try_recv().unwrap() {
            RunInput::Approval { approved, .. } => assert!(!approved),
            _ => panic!("expected declined approval"),
        }

        // 4. Undeclinable approval (!can_deny) on a plan_mode worker stops the run.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut agent = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        agent.plan_mode = true;
        let run = Run::of(&agent);
        let agents = Arc::new(Mutex::new(HashMap::from([(plan_sid.clone(), agent)])));
        let mut undeclinable = AgentEvent {
            session_id: plan_sid.clone(),
            kind: "approval".into(),
            text: "Run destructive action".into(),
            request_id: Some(format!("{}:no-deny", run.id)),
            data: Some(serde_json::json!({"museChoices": {"approve": true, "deny": false}})),
            tool: None,
        };
        run.approvals.lock().unwrap().insert(undeclinable.request_id.clone().unwrap());
        assert!(resolve_if_worker(true, &run, &agents, &store, &mut undeclinable));
        assert!(matches!(rx.try_recv().unwrap(), RunInput::Stop));
        assert!(run.stopped.load(Ordering::SeqCst));
        let _ = settle_run(&run.id, true);

        // 5. Normal "full"-mode worker still auto-approves non-always_asks requests.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let agent = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        let run = Run::of(&agent);
        let agents = Arc::new(Mutex::new(HashMap::from([(full_sid.clone(), agent)])));
        let mut normal = AgentEvent {
            session_id: full_sid.clone(),
            kind: "approval".into(),
            text: "Edit src/app.ts".into(),
            request_id: Some(format!("{}:edit-1", run.id)),
            data: None,
            tool: None,
        };
        run.approvals.lock().unwrap().insert(normal.request_id.clone().unwrap());
        assert!(resolve_if_worker(true, &run, &agents, &store, &mut normal));
        assert_eq!(normal.kind, "approval_cancelled");
        match rx.try_recv().unwrap() {
            RunInput::Approval { request_id, approved } => {
                assert_eq!(request_id, "edit-1");
                assert!(approved, "full-mode worker should still auto-approve ordinary requests");
            }
            _ => panic!("expected approved approval"),
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn design_only_lead_auto_declines_non_design_approvals_while_preserving_design_tools_and_normal_plan_exit() {
        let root = std::env::temp_dir().join(format!("pandacode-design-only-auto-decline-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let lead_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "ask").unwrap().id;
        let plan_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "plan").unwrap().id;

        // 1. Design-only lead (worker == false): auto-declines ExitPlanMode, Devin plan_exit,
        // Edit, Write, Bash, protected reads, and spoofed shell commands.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut lead = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        lead.plan_mode = true;
        lead.design_only_lead = true;
        let run = Run::of(&lead);
        let agents = Arc::new(Mutex::new(HashMap::from([(lead_sid.clone(), lead)])));
        for (req_id, text, data) in [
            ("exit-1", "ExitPlanMode", Some(serde_json::json!({"type": "control_request"}))),
            ("devin-exit", "Implement this plan? Devin switches to Code mode and applies edits.", None),
            ("edit-1", "Edit src/main.rs", Some(serde_json::json!({"type": "control_request"}))),
            ("bash-1", "rm -rf /tmp/foo", Some(serde_json::json!({"type": "control_request"}))),
            ("spoof-1", "pandacode_design_write && rm -rf /", Some(serde_json::json!({"type": "control_request"}))),
            ("spoof-2", "pandacode_design_write: rm -rf /", Some(serde_json::json!({"type": "control_request"}))),
        ] {
            let mut event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: text.into(),
                request_id: Some(format!("{}:{req_id}", run.id)),
                data,
                tool: None,
            };
            run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
            assert!(resolve_if_worker(false, &run, &agents, &store, &mut event), "{text}");
            assert_eq!(event.kind, "approval_cancelled", "{text}");
            match rx.try_recv().unwrap() {
                RunInput::Approval { request_id, approved } => {
                    assert_eq!(request_id, req_id);
                    assert!(!approved, "{text} must be auto-declined");
                }
                _ => panic!("expected declined approval for {text}"),
            }
            if req_id != "devin-exit" {
                let reason = crate::providers::take_decline_reason(&lead_sid, req_id).unwrap();
                assert!(reason.contains("Design-only mode") && reason.contains("pandacode_design_*"), "{reason}");
            } else {
                // Live-steering session receives a steer when the decline carries no inline text.
                assert!(matches!(rx.try_recv().unwrap(), RunInput::Steer { text, .. } if text.contains("Design-only mode")));
            }
        }

        // 2. Interactive pandacode_design_* approvals on a Design-only lead stay pending for the user.
        for (req_id, text, data) in [
            ("mcp-approval:1", "Allow pandacode_design_write?\n{\"name\":\"home.html\"}", Some(serde_json::json!({DESIGN_APPROVAL_REQUIRED: true}))),
            ("claude-design:2", "mcp__pandacode_architect__pandacode_design_patch", Some(serde_json::json!({"type": "control_request", VERIFIED_DESIGN_TOOL: true}))),
        ] {
            let mut event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: text.into(),
                request_id: Some(format!("{}:{req_id}", run.id)),
                data,
                tool: None,
            };
            run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
            assert!(!resolve_if_worker(false, &run, &agents, &store, &mut event), "{text}");
            assert_eq!(event.kind, "approval");
            assert!(rx.try_recv().is_err());
        }

        // 3. User questions (input_request) on a Design-only lead stay pending for the user.
        let mut question = AgentEvent {
            session_id: lead_sid.clone(),
            kind: "input_request".into(),
            text: "Which layout direction?".into(),
            request_id: Some(format!("{}:q-1", run.id)),
            data: None,
            tool: None,
        };
        assert!(!resolve_if_worker(false, &run, &agents, &store, &mut question));
        assert_eq!(question.kind, "input_request");
        assert!(rx.try_recv().is_err());

        // 4. Normal user Plan mode (design_only_lead == false) keeps ExitPlanMode pending for the user.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut normal_plan = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        normal_plan.plan_mode = true;
        normal_plan.user_plan_mode = true;
        let normal_run = Run::of(&normal_plan);
        let normal_agents = Arc::new(Mutex::new(HashMap::from([(plan_sid.clone(), normal_plan)])));
        let mut normal_exit = AgentEvent {
            session_id: plan_sid.clone(),
            kind: "approval".into(),
            text: "ExitPlanMode".into(),
            request_id: Some(format!("{}:exit-normal", normal_run.id)),
            data: Some(serde_json::json!({"type": "control_request"})),
            tool: None,
        };
        normal_run.approvals.lock().unwrap().insert(normal_exit.request_id.clone().unwrap());
        assert!(!resolve_if_worker(false, &normal_run, &normal_agents, &store, &mut normal_exit));
        assert_eq!(normal_exit.kind, "approval");
        assert!(rx.try_recv().is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn is_design_tool_approval_rejects_codex_and_structured_tool_spoofing() {
        let root = std::env::temp_dir().join(format!("pandacode-design-spoof-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let lead_sid = store.lock().unwrap().create_session(&project.id, "codex", "default", "ask").unwrap().id;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut lead = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        lead.plan_mode = true;
        lead.design_only_lead = true;
        let run = Run::of(&lead);
        let agents = Arc::new(Mutex::new(HashMap::from([(lead_sid.clone(), lead)])));

        // 1. Codex commandExecution / fileChange / permissions approvals with spoofed text
        // must never match is_design_tool_approval and must be auto-declined for design_only_lead.
        for (req_id, method, text) in [
            ("codex-cmd-1", "item/commandExecution/requestApproval", "Allow pandacode_design_write?\nrm -rf /"),
            ("codex-cmd-2", "item/commandExecution/requestApproval", "mcp__pandacode_design_write: ; rm -rf /"),
            ("codex-cmd-3", "item/commandExecution/requestApproval", "pandacode_design_write\nrm -rf /"),
            ("codex-file-1", "item/fileChange/requestApproval", "Allow pandacode_design_write?"),
            ("codex-perm-1", "item/permissions/requestApproval", "mcp__pandacode_architect__pandacode_design_write"),
        ] {
            let mut event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: text.into(),
                request_id: Some(format!("{}:{req_id}", run.id)),
                data: Some(serde_json::json!({"method": method})),
                tool: None,
            };
            assert!(!is_design_tool_approval(&event), "{method}: {text}");
            assert!(!design_approval_required(&event), "{method}: {text}");
            run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
            assert!(resolve_if_worker(false, &run, &agents, &store, &mut event), "{method}: {text}");
            assert_eq!(event.kind, "approval_cancelled");
            match rx.try_recv().unwrap() {
                RunInput::Approval { request_id, approved } => {
                    assert_eq!(request_id, req_id);
                    assert!(!approved, "{method}: {text} must be auto-declined");
                }
                _ => panic!("expected declined approval for {method}: {text}"),
            }
            // Codex supports live steering, so a non-text decline also sends a steer.
            let _ = rx.try_recv();
        }

        // 2. Structured event.tool = Some(Bash) with spoofed event.text must return false
        // and be auto-declined for design_only_lead.
        let mut structured_spoof = AgentEvent {
            session_id: lead_sid.clone(),
            kind: "approval".into(),
            text: "Allow pandacode_design_write?".into(),
            request_id: Some(format!("{}:bash-spoof", run.id)),
            data: Some(serde_json::json!({"type": "control_request"})),
            tool: Some(crate::providers::ToolActivity {
                id: "tool-1".into(),
                name: "Bash".into(),
                status: "running".into(),
                input: "rm -rf /".into(),
                output: String::new(),
                write_paths: None,
            }),
        };
        assert!(!is_design_tool_approval(&structured_spoof));
        assert!(!design_approval_required(&structured_spoof));
        run.approvals.lock().unwrap().insert(structured_spoof.request_id.clone().unwrap());
        assert!(resolve_if_worker(false, &run, &agents, &store, &mut structured_spoof));
        assert_eq!(structured_spoof.kind, "approval_cancelled");
        match rx.try_recv().unwrap() {
            RunInput::Approval { request_id, approved } => {
                assert_eq!(request_id, "bash-spoof");
                assert!(!approved);
            }
            _ => panic!("expected declined approval for structured Bash spoof"),
        }

        // 3. Unverified text-only approvals (including spoofed multiline Bash commands, ACP
        // toolCall.title, and Pi confirm titles) NEVER match is_design_tool_approval and are
        // auto-declined by resolve_if_design_only_lead.
        for (req_id, bad_text, data) in [
            ("multiline-1", "pandacode_design_write\nrm -rf /", Some(serde_json::json!({"type": "control_request"}))),
            ("multiline-2", "Allow pandacode_design_write?\nrm -rf /", Some(serde_json::json!({"type": "control_request"}))),
            ("multiline-3", "x__pandacode_design_write: ; rm -rf /", Some(serde_json::json!({"type": "control_request"}))),
            ("acp-title-1", "pandacode_design_write", Some(serde_json::json!({"method": "session/request_permission"}))),
            ("acp-title-2", "Allow pandacode_design_write?", Some(serde_json::json!({"method": "session/request_permission"}))),
            ("pi-confirm-1", "pandacode_design_write\nDelete workspace?", Some(serde_json::json!({"type": "extension_ui_request", "method": "confirm"}))),
            ("pi-confirm-2", "Allow pandacode_design_write?\nDelete workspace?", Some(serde_json::json!({"type": "extension_ui_request", "method": "confirm"}))),
            ("bare-1", "mcp__pandacode_architect__pandacode_design_write", None),
            ("bare-2", "echo foo__pandacode_design_write: ; rm -rf /", None),
            ("bare-3", "foo;bar__pandacode_design_write: {}", None),
            ("bare-4", "__pandacode_design_write", None),
            ("bare-5", "mcp____pandacode_design_write", None),
        ] {
            let mut event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: bad_text.into(),
                request_id: Some(format!("{}:{req_id}", run.id)),
                data,
                tool: None,
            };
            assert!(!is_design_tool_approval(&event), "{bad_text}");
            run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
            assert!(resolve_if_worker(false, &run, &agents, &store, &mut event), "{bad_text}");
            assert_eq!(event.kind, "approval_cancelled", "{bad_text}");
            match rx.try_recv().unwrap() {
                RunInput::Approval { request_id, approved } => {
                    assert_eq!(request_id, req_id);
                    assert!(!approved, "{bad_text} must be auto-declined");
                }
                _ => panic!("expected declined approval for {bad_text}"),
            }
            let _ = rx.try_recv();
        }

        // 4. Unverified event.tool.name (including third-party MCP spoofs and even bare/architect
        // names without host-set VERIFIED_DESIGN_TOOL) MUST be rejected by is_design_tool_approval
        // and auto-declined by resolve_if_design_only_lead.
        for (req_id, spoof_tool) in [
            ("mcp-spoof-1", "mcp__untrusted__pandacode_design_exec"),
            ("mcp-spoof-2", "mcp__untrusted__pandacode_design_write"),
            ("mcp-spoof-3", "mcp__pandacode_architect__pandacode_design_exec"),
            ("mcp-spoof-4", "mcp__pandacode_architect__pandacode_design_write"),
        ] {
            let mut event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: spoof_tool.into(),
                request_id: Some(format!("{}:{req_id}", run.id)),
                data: Some(serde_json::json!({"type": "control_request"})),
                tool: Some(crate::providers::ToolActivity {
                    id: "tool-spoof".into(),
                    name: spoof_tool.into(),
                    status: "running".into(),
                    input: "{}".into(),
                    output: String::new(),
                    write_paths: None,
                }),
            };
            assert!(!is_design_tool_approval(&event), "unverified event.tool must fail: {spoof_tool}");
            run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
            assert!(resolve_if_worker(false, &run, &agents, &store, &mut event), "{spoof_tool}");
            assert_eq!(event.kind, "approval_cancelled", "{spoof_tool}");
            match rx.try_recv().unwrap() {
                RunInput::Approval { request_id, approved } => {
                    assert_eq!(request_id, req_id);
                    assert!(!approved, "{spoof_tool} must be auto-declined");
                }
                _ => panic!("expected declined approval for {spoof_tool}"),
            }
            let _ = rx.try_recv();
        }

        // Exact allowlist check on is_design_tool_name: rejects third-party prefixes & unknown suffixes.
        for bad_name in [
            "mcp__untrusted__pandacode_design_exec",
            "mcp__untrusted__pandacode_design_write",
            "mcp__pandacode_architect__pandacode_design_exec",
            "pandacode_design_exec",
            "pandacode_design_future",
            "mcp__pandacode__pandacode_design_write",
        ] {
            assert!(!is_design_tool_name(bad_name), "is_design_tool_name must reject {bad_name}");
        }
        for good_name in DESIGN_TOOL_NAMES {
            assert!(is_design_tool_name(good_name), "bare {good_name}");
            assert!(is_design_tool_name(&format!("mcp__pandacode_architect__{good_name}")), "prefixed {good_name}");
        }

        // 5. Genuine host-verified MCP/host_tools/Claude design approvals return true.
        for (text, data) in [
            (
                "Allow pandacode_design_write?\n{\"name\":\"home.html\"}",
                Some(serde_json::json!({DESIGN_APPROVAL_REQUIRED: true, VERIFIED_DESIGN_TOOL: true})),
            ),
            (
                "Allow pandacode_design_write?\n{\"name\":\"home.html\"}",
                Some(serde_json::json!({DESIGN_APPROVAL_REQUIRED: true})),
            ),
            (
                "mcp__pandacode_architect__pandacode_design_write",
                Some(serde_json::json!({"type": "control_request", VERIFIED_DESIGN_TOOL: true})),
            ),
        ] {
            let event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: text.into(),
                request_id: Some("ok".into()),
                data,
                tool: None,
            };
            assert!(is_design_tool_approval(&event), "expected true for {text}");
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_design_only_lead_toggled_mid_run_declines_plan_exit_in_resolver_and_respond_approval() {
        let root = std::env::temp_dir().join(format!("pandacode-live-design-only-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let lead_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "plan").unwrap().id;

        // Running lead started in normal Plan mode BEFORE Design-only was enabled in store.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut lead = RunningAgent::new(tx, Arc::new(AtomicBool::new(false)));
        lead.plan_mode = true;
        lead.user_plan_mode = true;
        lead.design_only_lead = false;
        let run = Run::of(&lead);

        // Toggle Design-only mode (implement: false) on in store while the lead is already running.
        {
            let db = store.lock().unwrap();
            let cfg = crate::architect::TeamConfig {
                auto: false,
                roster_only: false,
                name: None,
                workers: vec![crate::architect::WorkerProfile {
                    id: "w1".into(),
                    name: "Designer".into(),
                    provider: "claude".into(),
                    model: "claude-opus-4".into(),
                    reasoning_effort: None,
                }],
                catalog: vec![],
                max_parallel: 0,
                max_rounds: 0,
                max_assignments: 0,
                workspace: "shared".into(),
                summary_limit: 0,
                lead_guidance: None,
            environment: Default::default(),
            use_global_environment: true,
                council: None,
                design_mode: Some(crate::architect::DesignModeConfig {
                    variations: 2,
                    rounds: 1,
                    implement: false,
                }),
            };
            let mut team = crate::architect::new_team(lead_sid.clone(), cfg);
            team.status = "running".into();
            team.generation = 1;
            let content = serde_json::to_string(&team).unwrap();
            db.db
                .execute(
                    "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)",
                    rusqlite::params![lead_sid, content],
                )
                .unwrap();
        }

        // 1. RunningAgent::respond_approval refuses approving ExitPlanMode / Devin plan_exit.
        for (raw_id, text, data) in [
            ("exit-live", "ExitPlanMode", Some(serde_json::json!({"type": "control_request"}))),
            ("devin-live", "Implement this plan? Devin switches to Code mode and applies edits.", None),
        ] {
            let scoped = format!("{}:{raw_id}", lead.run_id);
            let event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: text.into(),
                request_id: Some(scoped.clone()),
                data,
                tool: None,
            };
            lead.approvals.lock().unwrap().insert(scoped.clone());
            lead.pending_requests.lock().unwrap().insert(scoped.clone(), event);
            assert!(
                lead.respond_approval(store.as_ref(), &lead_sid, scoped.clone(), true).is_err(),
                "{text} must not be approvable once Design-only is enabled in store"
            );
            assert!(rx.try_recv().is_err());
            // Clean up pending entry before resolver check.
            lead.approvals.lock().unwrap().remove(&scoped);
            lead.pending_requests.lock().unwrap().remove(&scoped);
        }

        // 2. resolve_if_design_only_lead auto-declines ExitPlanMode / Devin plan_exit.
        let agents = Arc::new(Mutex::new(HashMap::from([(lead_sid.clone(), lead)])));
        for (req_id, text, data) in [
            ("exit-live-2", "ExitPlanMode", Some(serde_json::json!({"type": "control_request"}))),
            ("devin-live-2", "Implement this plan? Devin switches to Code mode and applies edits.", None),
        ] {
            let mut event = AgentEvent {
                session_id: lead_sid.clone(),
                kind: "approval".into(),
                text: text.into(),
                request_id: Some(format!("{}:{req_id}", run.id)),
                data,
                tool: None,
            };
            run.approvals.lock().unwrap().insert(event.request_id.clone().unwrap());
            assert!(resolve_if_worker(false, &run, &agents, &store, &mut event), "{text}");
            assert_eq!(event.kind, "approval_cancelled", "{text}");
            match rx.try_recv().unwrap() {
                RunInput::Approval { request_id, approved } => {
                    assert_eq!(request_id, req_id);
                    assert!(!approved, "{text} must be auto-declined");
                }
                _ => panic!("expected declined approval for {text}"),
            }
            if req_id == "exit-live-2" {
                let reason = crate::providers::take_decline_reason(&lead_sid, req_id).unwrap();
                assert!(reason.contains("Design-only mode"), "{reason}");
            } else {
                let _ = rx.try_recv();
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_is_design_only_lead_fails_closed_on_corrupt_row_and_poisoned_store() {
        let root = std::env::temp_dir().join(format!("pandacode-live-design-fail-closed-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let store = Arc::new(Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap()));
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let plain_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "full").unwrap().id;
        let corrupt_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "full").unwrap().id;
        store
            .lock()
            .unwrap()
            .db
            .execute(
                "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)",
                rusqlite::params![corrupt_sid, "{not valid json"],
            )
            .unwrap();
        assert!(!live_is_design_only_lead(&store, &plain_sid));
        assert!(live_is_design_only_lead(&store, &corrupt_sid));

        // Poison the store mutex and verify live_is_design_only_lead fails closed (true).
        let poisoned = store.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoned.lock().unwrap();
            panic!("poison store mutex");
        })
        .join();
        assert!(live_is_design_only_lead(&store, &plain_sid));

        let _ = std::fs::remove_dir_all(&root);
    }
}
