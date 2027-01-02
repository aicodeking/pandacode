//! Starts not linked yet, beside `mirror.rs`: Stop while images upload (no row exists then), what a
//! pending start blocks, the retries on a reachable host, a started task this computer can't save, and
//! starts that end without the host's word (a sign-out, a stop nobody confirmed).
use super::{cancel_outcome, client, commit, end_failed, failed, remote, resume_start, settle_cancel, start_row, start_state, subscribe_soon, Cancel, StartState, Committed, Launch, PendingStart, Viewer, START_POLL, START_TIMEOUT};
use crate::remote::{grants::complete_list, routes, Inner};
use crate::{AppState, Result};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Manager;
use tokio::sync::Notify;

/// `reason` of a start whose task ran on the other computer but could not be saved here, sent once it
/// is stopped there: the window shows the text as it is and offers Retry.
pub(super) const NOT_SAVED: &str = "not_saved";
/// How both texts about such a task begin; a kept row shows them without "could not start".
pub(super) const STARTED_ON: &str = "The task started on ";
/// `reason` of a start this computer can't learn the end of: its task may be running there.
pub(super) const MAY_HAVE_RUN: &str = "may_have_run";
/// `reason` of the frame after such a start's own, once its host confirmed that it stopped it unmade.
const STOP_CONFIRMED: &str = "stop_confirmed";
/// How the text of [`MAY_HAVE_RUN`] ends; a kept row shows it without "could not start".
pub(super) const CHECK_THERE: &str = "Check there before you send it again.";
/// The host has no record of the start (it never heard of it, restarted, or forgot one that ended over
/// an hour ago), or refused to say.
pub(super) const LOST_TRACK: &str = "The other computer can't say how this start ended.";

pub(super) fn may_have_run(host: &str, why: &str) -> String {
    format!("{host} {why} and may already be working on it. {CHECK_THERE}")
}

/// A start whose mirror row is not made yet.
pub(super) struct Upload {
    draft: Option<String>,
    cancel: Arc<Notify>,
    signed_out: bool,
}

/// A start the user gave up on: its computer, and whether a call that stops it there is under way.
pub(super) struct GivenUp {
    device: String,
    busy: bool,
}

/// Why an upload ended with this computer's sign-out: no task was made.
const UPLOAD_SIGNED_OUT: &str = "This computer signed out before the task was sent.";

impl PendingStart {
    /// It ends without the host's word: nothing more is asked or linked for it.
    pub(super) fn over(&self) -> bool {
        self.signed_out || self.ending
    }
}

impl Viewer {
    /// What a sign-out leaves: nothing of the old account but its starts, which still block their
    /// queues until [`end_signed_out`] ends them. Uploads end at once.
    pub(in crate::remote) fn signed_out(self) -> Self {
        let mut left = Self { starts: self.starts, uploads: self.uploads, ended: self.ended, ..Default::default() };
        left.starts.values_mut().for_each(|start| start.signed_out = true);
        for upload in left.uploads.values_mut() {
            upload.signed_out = true;
            upload.cancel.notify_one();
        }
        left
    }

    /// The start of `local`, unless it is ending.
    pub(super) fn open_start(&self, local: &str) -> Option<&PendingStart> {
        self.starts.get(local).filter(|start| !start.over())
    }

    /// The start `start_id`, while it is still the one open on `local`: the same row may have been sent again.
    pub(super) fn own_start(&self, local: &str, start_id: &str) -> Option<&PendingStart> {
        self.open_start(local).filter(|start| start.start_id == start_id)
    }

    /// Whether the task of `start_id` belongs to `local`: that start is open there, or linked it already.
    pub(super) fn may_link(&self, local: &str, start_id: &str) -> bool {
        self.own_start(local, start_id).is_some() || self.ended.get(start_id) == Some(&true)
    }

    /// Whether the caller is the one to end this start. It stays pending until its row is put back.
    pub(super) fn claim_end(&mut self, local: &str, start_id: &str) -> bool {
        self.starts.get_mut(local).filter(|start| start.start_id == start_id).is_some_and(|start| !std::mem::replace(&mut start.ending, true))
    }

    /// Whether a start of `id`, the draft it was sent from or its own row, has not linked or failed yet.
    pub(crate) fn starting(&self, id: &str) -> bool {
        let sent_from = |draft: &Option<String>| draft.as_deref() == Some(id);
        self.starts.contains_key(id) || self.starts.values().any(|start| sent_from(&start.draft)) || self.uploads.values().any(|upload| sent_from(&upload.draft))
    }

    /// Whether an active pending start links draft `from` to mirror row `to`.
    pub(crate) fn links(&self, from: &str, to: &str) -> bool {
        self.open_start(to).is_some_and(|start| start.draft.as_deref() == Some(from))
    }

    /// Forgets a start that ended; whether the user had stopped it. One that [`MAY_HAVE_RUN`] is noted
    /// nowhere: a page that asks later then warns about it, as about any start nobody knows the end of.
    pub(super) fn end(&mut self, local: &str, start_id: &str, linked: bool, reason: Option<&str>) -> bool {
        if linked || reason != Some(MAY_HAVE_RUN) {
            self.ended.insert(start_id.to_owned(), linked);
        }
        if self.starts.get(local).is_none_or(|start| start.start_id != start_id) {
            return false;
        }
        self.starts.remove(local).is_some_and(|start| start.cancelling)
    }

    /// Notes that a stopped start is given up on; its row and itself, to be ended.
    fn give_up(&mut self, local: &str, start_id: Option<&str>) -> Option<(String, PendingStart)> {
        let row = start_row(self, local, start_id)?;
        let start = self.open_start(&row).filter(|start| start.cancelling)?.clone();
        self.given_up.insert(start.start_id.clone(), GivenUp { device: start.device.clone(), busy: false });
        Some((row, start))
    }

    /// Notes a start whose task nobody here will show, to be stopped on its host. False when a call that
    /// stops it is under way already.
    fn stop_later(&mut self, start: &PendingStart) -> bool {
        let entry = self.given_up.entry(start.start_id.clone()).or_insert_with(|| GivenUp { device: start.device.clone(), busy: false });
        !std::mem::replace(&mut entry.busy, true)
    }

    /// The starts to stop on hosts that are online, with no call for them under way (now one is).
    fn ready_given_up(&mut self, online: &HashSet<String>) -> Vec<(String, String)> {
        self.given_up.iter_mut().filter(|(_, entry)| !entry.busy && online.contains(&entry.device)).map(|(start_id, entry)| {
            entry.busy = true;
            (start_id.clone(), entry.device.clone())
        }).collect()
    }

    /// Registers a start before anything of it runs, so Stop finds it from its first moment.
    pub(super) fn begin_upload(&mut self, start_id: &str, draft: Option<String>) -> Arc<Notify> {
        let cancel = Arc::new(Notify::new());
        self.uploads.insert(start_id.to_owned(), Upload { draft, cancel: cancel.clone(), signed_out: false });
        cancel
    }

    /// The row is made next, under the same lock: refused when Stop or a sign-out ended the upload first.
    pub(super) fn end_upload(&mut self, start_id: &str) -> Result<()> {
        if self.uploads.get(start_id).is_none_or(|upload| upload.signed_out) {
            return Err(crate::remote::start::CANCELLED.into());
        }
        self.uploads.remove(start_id);
        Ok(())
    }

    /// The error of an upload that ended with `error`, which a sign-out may have caused.
    fn upload_error(&self, start_id: &str, error: String) -> String {
        if self.uploads.get(start_id).is_some_and(|upload| upload.signed_out) { UPLOAD_SIGNED_OUT.into() } else { error }
    }

    /// The start still uploading named by `start_id`, else sent from `local`: its id and draft.
    pub(super) fn uploading(&self, local: &str, start_id: Option<&str>) -> Option<(String, Option<String>)> {
        let named = start_id.and_then(|id| self.uploads.get_key_value(id));
        named.or_else(|| self.uploads.iter().find(|(_, upload)| upload.draft.as_deref() == Some(local))).map(|(id, upload)| (id.clone(), upload.draft.clone()))
    }

    /// Stops an upload. False when its row was made meanwhile: that start is in `starts` now.
    pub(super) fn stop_upload(&mut self, start_id: &str) -> bool {
        self.uploads.remove(start_id).map(|upload| upload.cancel.notify_one()).is_some()
    }

    /// `remote_starts`' reply.
    fn starts_reply(&self) -> Value {
        let pending: Vec<&String> = self.starts.values().map(|start| &start.start_id).chain(self.uploads.keys()).collect();
        let ended = |linked: bool| self.ended.iter().filter(|(_, was)| **was == linked).map(|(id, _)| id).collect::<Vec<_>>();
        json!({"pending": pending, "linked": ended(true), "failed": ended(false)})
    }
}

/// Whether a start of `id` is pending, so nothing queued under it may run yet.
pub(crate) fn starting(app: &tauri::AppHandle, id: &str) -> bool {
    remote(app).lock().viewer.starting(id)
}

/// Runs `f` while holding the remote lock before the caller takes `AppState::store` (matching
/// `commit` and `attach_own`'s lock order), closing the TOCTOU window between checking pending
/// starts and mutating queued messages.
pub(crate) fn with_viewer<T>(app: &tauri::AppHandle, f: impl FnOnce(&Viewer) -> T) -> T {
    let state = remote(app);
    let inner = state.lock();
    f(&inner.viewer)
}

/// Tells the window why a background cancel retry did not settle yet, without ending the start
/// or clearing `cancelling`.
pub(super) fn cancel_refused(app: &tauri::AppHandle, device: &str, start_id: &str, error: &str) {
    use tauri::Emitter;
    let _ = app.emit(
        "remote://start-progress",
        json!({"deviceId": device, "startId": start_id, "repo": null, "stage": "starting", "percent": null, "detail": error, "reason": "cancel_refused"}),
    );
}

/// This run's starts by `startId`: `pending`, `linked` and `failed` (none of them may have run). A page that loads mid-start asks
/// which stored prompts were never sent (src/remote-progress.ts).
#[tauri::command]
pub async fn remote_starts(app: tauri::AppHandle) -> Result<Value> {
    Ok(remote(&app).lock().viewer.starts_reply())
}

/// Forgets an upload whose caller went away before it ended.
struct Uploading<'a>(&'a tauri::AppHandle, &'a str);

impl Drop for Uploading<'_> {
    fn drop(&mut self) {
        let state = remote(self.0);
        let mut inner = state.lock();
        if inner.viewer.uploads.remove(self.1).is_some() {
            inner.viewer.ended.insert(self.1.to_owned(), false);
        }
    }
}

/// Runs `work` until it ends or the start is stopped.
pub(super) async fn unless_stopped<T>(cancel: &Notify, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::select! {
        biased;
        _ = cancel.notified() => Err(crate::remote::start::CANCELLED.into()),
        outcome = work => outcome,
    }
}

/// [`commit`] for the window's own start, which Stop can end while its images still upload.
pub(super) async fn commit_stoppable(app: &tauri::AppHandle, request: Launch) -> Result<Committed> {
    let (start_id, device, draft) = (request.start_id.clone().unwrap_or_default(), request.device.clone(), request.draft.clone());
    let cancel = remote(app).lock().viewer.begin_upload(&start_id, draft.clone());
    let uploading = Uploading(app, &start_id);
    // From here on, not from the row: an upload that fails or is cut off leaves the queue as much for that computer.
    let marked = draft.as_deref().map_or(Ok(()), |draft| super::lock(&app.state::<AppState>())?.mark_unstarted(draft));
    let outcome = unless_stopped(&cancel, async { marked?; commit(app, request).await }).await.map_err(|error| remote(app).lock().viewer.upload_error(&start_id, error));
    if let Err(error) = &outcome {
        hold(app, draft.as_deref(), error);
        remote(app).lock().viewer.ended.insert(start_id.clone(), false);
        drop(uploading);
        failed(app, &device, &start_id, error, None);
    }
    outcome
}

/// Holds the follow-ups typed while a start ran, before it stops counting as pending: they were
/// meant for the other computer and never run here by themselves.
fn hold(app: &tauri::AppHandle, draft: Option<&str>, error: &str) {
    if let Some(draft) = draft {
        crate::headless::hold_queue(app, draft, super::hold_reason(error));
    }
}

/// Stops a start whose images are still uploading: there is no row or host task to end.
pub(super) fn cancel_upload(app: &tauri::AppHandle, local: &str, start_id: Option<&str>) -> bool {
    let Some((id, draft)) = remote(app).lock().viewer.uploading(local, start_id) else { return false };
    hold(app, draft.as_deref(), crate::remote::start::CANCELLED);
    remote(app).lock().viewer.stop_upload(&id)
}

/// The wait before asking an online host again after `tries` calls in a row that settled nothing:
/// 3 s, doubling to 24 s, while `left` lasts. None: the next subscribe round asks (presence brings one).
pub(super) fn ask_again(online: bool, tries: u32, left: Duration) -> Option<Duration> {
    (online && !left.is_zero()).then(|| START_POLL * (1 << tries.min(3)))
}

/// Whether a call to `device` can leave now. Presence keeps saying "online" after this computer's own
/// socket drops; a `direct` link still carries calls then.
fn reachable(inner: &Inner, device: &str, direct: bool) -> bool {
    (inner.connected || direct) && inner.devices.iter().any(|d| d.id == device && d.online)
}

/// The wait before asking about the start of `local` again ([`ask_again`]). None leaves it to the next
/// round, under the same lock as the check, so a reconnect at that moment finds it. None too once
/// `start_id` is no longer the row's start, which is then left alone.
pub(in crate::remote) fn pause(inner: &mut Inner, local: &str, start_id: &str, direct: bool, tries: u32, left: Duration) -> Option<Duration> {
    let device = inner.viewer.own_start(local, start_id)?.device.clone();
    let wait = ask_again(reachable(inner, &device, direct), tries, left);
    inner.viewer.starts.get_mut(local)?.busy = wait.is_some();
    wait
}

/// The starts on computers that left the account: a whole presence list no longer names them, so
/// nothing can be asked there any more.
fn left(inner: &Inner) -> Vec<(String, PendingStart)> {
    if !complete_list(inner.presence, &inner.devices, &inner.settings.device_id) {
        return Vec::new();
    }
    inner.viewer.starts.iter().filter(|(_, start)| !inner.devices.iter().any(|d| d.id == start.device)).map(|(local, start)| (local.clone(), start.clone())).collect()
}

/// Ends them: the prompt comes back, with a note that the task may still run there.
pub(super) fn end_left(app: &tauri::AppHandle) {
    let gone = left(&remote(app).lock());
    for (local, start) in gone {
        let error = may_have_run(&crate::remote::device_label(&start.device), "left this account during this start");
        end_failed(app, &app.state::<AppState>(), &local, &start, &error, Some(MAY_HAVE_RUN));
    }
}

/// Ends every start a sign-out or a change of relay cut off (`Inner::clear_sign_in`), once its lock is
/// released: the host can't be asked any more, so the prompt comes back with a note to check there.
pub(in crate::remote) fn end_signed_out(app: &tauri::AppHandle) {
    let gone = cut_off(&remote(app).lock().viewer);
    for (local, start) in gone {
        let error = may_have_run(&crate::remote::device_label(&start.device), SIGNED_OUT_MEANWHILE);
        end_failed(app, &app.state::<AppState>(), &local, &start, &error, Some(MAY_HAVE_RUN));
    }
}

const SIGNED_OUT_MEANWHILE: &str = "was starting this when this computer signed out";

fn cut_off(viewer: &Viewer) -> Vec<(String, PendingStart)> {
    viewer.starts.iter().filter(|(_, start)| start.signed_out).map(|(local, start)| (local.clone(), start.clone())).collect()
}

/// Ends a stopped start whose host has not confirmed the stop: the prompt comes back now, and the host
/// is told to stop it when it can be reached ([`stop_given_up`]).
// ponytail: kept in memory, so a quit forgets it and the text says so; save it with the store if that bites.
pub(super) fn give_up(app: &tauri::AppHandle, state: &AppState, local: &str, start_id: Option<&str>) -> Result<Value> {
    let Some((row, start)) = remote(app).lock().viewer.give_up(local, start_id) else { return Err("That task is not starting.".into()) };
    end_failed(app, state, &row, &start, &given_up_text(&crate::remote::device_label(&start.device)), Some(MAY_HAVE_RUN));
    subscribe_soon(app);
    Ok(json!({"cancelled": true}))
}

fn given_up_text(host: &str) -> String {
    format!("{host} has not confirmed the stop and may already be working on it. PandaCode keeps trying to stop it until nothing is left to stop there, you quit PandaCode or sign out. {CHECK_THERE}")
}

/// Tells the online hosts to stop the starts the user gave up on.
pub(super) fn stop_given_up(app: &tauri::AppHandle, online: &HashSet<String>) {
    let ready = remote(app).lock().viewer.ready_given_up(online);
    for (start_id, device) in ready {
        tauri::async_runtime::spawn(stop_there(app.clone(), start_id, device));
    }
}

async fn stop_there(app: tauri::AppHandle, start_id: String, device: String) {
    let deadline = Instant::now() + START_TIMEOUT;
    let mut tries = 0;
    let stopped = loop {
        let round = stop_round(&start_id, |method, params| client::call(&app, &device, method, params)).await;
        if round != Round::Again {
            break round;
        }
        let direct = routes::direct(&device);
        let pause = {
            let state = remote(&app);
            let mut inner = state.lock();
            let pause = ask_again(reachable(&inner, &device, direct), tries, deadline.saturating_duration_since(Instant::now()));
            // Gone with a sign-out: nobody can be asked any more.
            let Some(entry) = inner.viewer.given_up.get_mut(&start_id) else { return };
            entry.busy = pause.is_some();
            pause
        };
        let Some(pause) = pause else { return };
        tries += 1;
        tokio::time::sleep(pause).await;
    };
    let gone = remote(&app).lock().viewer.given_up.remove(&start_id).is_none();
    if stopped == Round::Unmade && !gone {
        let text = format!("{} confirmed the stop. You can send it again.", crate::remote::device_label(&device));
        failed(&app, &device, &start_id, &text, Some(STOP_CONFIRMED));
    }
}

/// How one try at stopping a start on its host ended.
#[derive(Debug, PartialEq)]
pub(in crate::remote) enum Round {
    /// Nothing is settled: a refusal ("Remote control is off"), or no answer.
    Again,
    /// Nothing is left to stop there; its task may have run.
    Over,
    /// The host was still working on the start and confirmed that it stopped it: no task was made.
    Unmade,
}

/// One try at that: cancelled, or its task stopped.
pub(in crate::remote) async fn stop_round<F: Future<Output = Result<Value>>>(start_id: &str, ask: impl Fn(&'static str, Value) -> F) -> Round {
    // A host that forgot the start (it restarted, say) confirms a cancel too, whatever became of the task.
    let running = start_state(&ask("task.startStatus", json!({"startId": start_id})).await) == StartState::Running;
    let session = match cancel_outcome(&ask("task.cancelStart", json!({"startId": start_id})).await) {
        Cancel::Cancelled => return if running { Round::Unmade } else { Round::Over },
        Cancel::Pending | Cancel::Refused(_) => return Round::Again,
        Cancel::Started(session) => session,
        Cancel::Unsupported | Cancel::TooLate => {
            let reply = ask("task.startStatus", json!({"startId": start_id})).await;
            match start_state(&reply) {
                StartState::Done(session, _) => session,
                // It failed there, or the host knows no such start; a refused question says neither.
                StartState::Failed(_) => return if reply.is_ok() { Round::Over } else { Round::Again },
                StartState::Running | StartState::Unreachable => return Round::Again,
            }
        }
    };
    match ask("task.stop", json!({"sessionId": session})).await {
        Err(error) if error != crate::storage::SESSION_NOT_FOUND => Round::Again,
        _ => Round::Over,
    }
}

/// After a cancel that settled nothing: asks again now, not at the next subscribe round. A start whose
/// own call still waits for its reply (`busy`) keeps waiting beside it.
pub(super) fn follow_cancel(app: &tauri::AppHandle, local: &str, start_id: &str) {
    let busy = remote(app).lock().viewer.starts.get_mut(local).filter(|start| start.start_id == start_id).map(|start| std::mem::replace(&mut start.busy, true));
    let (app, local, start_id) = (app.clone(), local.to_owned(), start_id.to_owned());
    match busy {
        Some(false) => drop(tauri::async_runtime::spawn(resume_start(app, local, start_id))),
        Some(true) => drop(tauri::async_runtime::spawn(cancel_until_heard(app, local, start_id))),
        None => {}
    }
}

/// What `cancel_until_heard` does after `settle_cancel` returns.
#[derive(Debug, PartialEq)]
pub(super) enum CancelLoopAction {
    /// Keep retrying after backoff while `start.cancelling` stays true.
    Retry,
    /// Log/report the refusal and keep retrying after backoff while `start.cancelling` stays true.
    RetryRefused(String),
    /// Settled; exit the loop.
    Done,
}

pub(super) fn cancel_loop_action(settled: Result<Value>) -> CancelLoopAction {
    match settled {
        Ok(reply) if reply["pending"] == true => CancelLoopAction::Retry,
        Ok(_) => CancelLoopAction::Done,
        Err(error) => CancelLoopAction::RetryRefused(error),
    }
}

async fn cancel_until_heard(app: tauri::AppHandle, local: String, start_id: String) {
    let deadline = Instant::now() + START_TIMEOUT;
    let mut tries = 0;
    loop {
        let Some(start) = remote(&app).lock().viewer.own_start(&local, &start_id).filter(|start| start.cancelling).cloned() else { return };
        let device = &start.device;
        let direct = routes::direct(device);
        let Some(pause) = ask_again(reachable(&remote(&app).lock(), device, direct), tries, deadline.saturating_duration_since(Instant::now())) else { return };
        tries += 1;
        tokio::time::sleep(pause).await;
        match cancel_outcome(&client::call(&app, device, "task.cancelStart", json!({"startId": start_id})).await) {
            Cancel::Pending => {}
            // The host is making the task: the start's own reply names it, and it is stopped then.
            Cancel::Unsupported | Cancel::TooLate => return,
            outcome => {
                let settled = settle_cancel(&app, &app.state::<AppState>(), &local, &start, outcome, true, false).await;
                match cancel_loop_action(settled) {
                    CancelLoopAction::Retry => {}
                    CancelLoopAction::RetryRefused(error) => {
                        eprintln!("PandaCode Connect: could not cancel a start on {}: {error}", crate::remote::device_label(device));
                        cancel_refused(&app, device, &start_id, &error);
                    }
                    CancelLoopAction::Done => return,
                }
            }
        }
    }
}

/// What an answer to `task.cancelStart` means for the start it was about.
#[derive(Debug, PartialEq)]
pub(super) enum Settle {
    /// Still open here, and its task was made: linked, then stopped.
    Link(String),
    /// Its own reply linked it first.
    AlreadyLinked,
    /// Its task was made after it ended here: stopped on the host, never linked.
    StopThere,
    /// Confirmed: its row is put back.
    End,
    /// It ended here before; nothing to do.
    Over,
    Unsettled,
    Refused(String),
}

/// Decides that by `start_id`, never by the row alone: `local` may have been sent again while the answer
/// was on its way, and that newer start is left as it is. `clear_on_refusal`: true only for the
/// synchronous `remote_cancel_start` IPC (whose UI caller catches `Err`); background cancel loops keep
/// `cancelling = true` so `Viewer::end` still stops a completed task and `Viewer::give_up` still matches.
pub(super) fn settle(viewer: &mut Viewer, local: &str, start_id: &str, outcome: Cancel, clear_on_refusal: bool) -> Settle {
    let open = viewer.own_start(local, start_id).is_some();
    match outcome {
        Cancel::Started(session) if open => Settle::Link(session),
        Cancel::Started(_) if viewer.may_link(local, start_id) => Settle::AlreadyLinked,
        Cancel::Started(_) => Settle::StopThere,
        Cancel::Cancelled if open => Settle::End,
        Cancel::Cancelled => Settle::Over,
        Cancel::Pending | Cancel::Unsupported | Cancel::TooLate => Settle::Unsettled,
        Cancel::Refused(error) => {
            if clear_on_refusal {
                if let Some(start) = viewer.starts.get_mut(local).filter(|start| start.start_id == start_id) {
                    start.cancelling = false;
                }
            }
            Settle::Refused(error)
        }
    }
}

/// Stops the task of a start that ended here before the host said it was made, asking until the host
/// confirms, as for one given up on.
pub(super) fn stop_unseen(app: &tauri::AppHandle, start: &PendingStart) -> Linked {
    if remote(app).lock().viewer.stop_later(start) {
        tauri::async_runtime::spawn(stop_there(app.clone(), start.start_id.clone(), start.device.clone()));
    }
    Linked::Stopped(crate::remote::start::CANCELLED.into())
}

/// How saving a started task here ended.
#[derive(Debug, PartialEq)]
pub(super) enum Linked {
    Saved,
    /// Not saved, and its host confirmed it is stopped there: it may be started again.
    Stopped(String),
    /// Not saved, and it may still run there: linked or stopped at a later try.
    Running(String),
}

/// Links a started task ([`super::try_link`]); one that can't be saved here is stopped on its host, so
/// it never runs on unseen and a Retry never starts a second one.
pub(super) async fn link_or_stop<F: Future<Output = Result<Value>>>(host: &str, link: impl FnMut() -> Result<()>, pause: Duration, stop: impl FnOnce() -> F) -> Linked {
    let Err(error) = super::try_link(link, pause).await else { return Linked::Saved };
    match stop().await {
        Err(refused) if refused != crate::storage::SESSION_NOT_FOUND => {
            eprintln!("PandaCode Connect: could not stop an unsaved task on {host}: {refused}");
            Linked::Running(format!("{STARTED_ON}{host}, but this computer could not save it ({error}), and {host} has not confirmed stopping it. Trying again…"))
        }
        _ => Linked::Stopped(format!("{STARTED_ON}{host}, but this computer could not save it ({error}), so it was stopped there.")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{abandon, attach, attach_own, failed_frame, link, sweep, LINK_TRIES};
    use super::*;
    use crate::remote::start::CANCELLED;
    use crate::storage::Store;
    use std::cell::RefCell;

    fn pending(start_id: &str, draft: &str) -> PendingStart {
        PendingStart { device: "host".into(), start_id: start_id.into(), draft: Some(draft.into()), created: true, busy: true, ..Default::default() }
    }

    fn queued(store: &Store, session: &str) -> Vec<String> {
        crate::message_queue::list(store, Some(session)).unwrap().into_iter().map(|entry| entry.text).collect()
    }

    #[tokio::test]
    async fn stop_during_an_image_upload_ends_the_start_before_it_makes_a_task() {
        let viewer = RefCell::new(Viewer::default());
        let cancel = viewer.borrow_mut().begin_upload("draft.1", Some("draft".into()));
        assert!(viewer.borrow().starting("draft"));
        let reached = Notify::new();
        let upload = async {
            reached.notify_one();
            std::future::pending::<()>().await;
            Ok(())
        };
        let stop = async {
            reached.notified().await;
            // The window may name only the draft, or the start.
            assert_eq!(viewer.borrow().uploading("draft", None).unwrap().0, "draft.1");
            let (id, draft) = viewer.borrow().uploading("another", Some("draft.1")).unwrap();
            assert_eq!(draft.as_deref(), Some("draft"));
            assert!(viewer.borrow_mut().stop_upload(&id));
        };
        let (outcome, ()) = tokio::join!(unless_stopped(&cancel, upload), stop);
        assert_eq!(outcome, Err(CANCELLED.to_string()));
        // An upload that ended at the same moment makes no row either.
        assert_eq!(viewer.borrow_mut().end_upload("draft.1"), Err(CANCELLED.to_string()));
        assert!(!viewer.borrow().starting("draft") && !viewer.borrow_mut().stop_upload("draft.1"));
        // Registered before the upload, which `commit` runs; the row is made only while it still is.
        let (source, mirror) = (include_str!("mirror_starts.rs"), include_str!("mirror.rs"));
        assert!(source.find(".begin_upload(&start_id").unwrap() < source.find("unless_stopped(&cancel, async { marked?; commit(").unwrap());
        assert!(mirror.find("images::send(app").unwrap() < mirror.find(".end_upload(start_id)?").unwrap() && mirror.find(".end_upload(start_id)?").unwrap() < mirror.find("commit_row(&mut inner, &store").unwrap());
    }

    #[test]
    fn a_pending_start_covers_its_draft_and_its_row() {
        let mut viewer = Viewer::default();
        viewer.starts.insert("copy".into(), pending("s1", "draft"));
        viewer.begin_upload("s2", Some("other".into()));
        assert!(["copy", "draft", "other"].iter().all(|id| viewer.starting(id)) && !viewer.starting("task"));
        viewer.ended.extend([("s3".to_string(), true), ("s4".to_string(), false)]);
        let reply = viewer.starts_reply();
        assert_eq!(reply, json!({"pending": ["s1", "s2"], "linked": ["s3"], "failed": ["s4"]}));
        // A late answer to a start that ended, or to an earlier one of the same draft, settles nothing.
        assert_eq!(super::super::after_start(&mut viewer, "copy", "s0", Ok("h1".into())), super::super::AfterStart::Settled);
        assert_eq!(super::super::after_start(&mut viewer, "copy", "s1", Ok("h1".into())), super::super::AfterStart::Link("h1".into()));
        assert!(viewer.starting("draft"), "pending until it is linked");
    }

    /// One call that timed out no longer waits for the next subscribe round, up to 9 minutes away.
    #[test]
    fn a_reachable_host_is_asked_again_soon_and_not_forever() {
        let left = Duration::from_secs(60);
        let waits: Vec<u64> = (0..6).map(|tries| ask_again(true, tries, left).unwrap().as_secs()).collect();
        assert_eq!(waits, [3, 6, 12, 24, 24, 24]);
        assert_eq!(ask_again(true, 0, Duration::ZERO), None, "bounded");
        assert_eq!(ask_again(false, 0, left), None, "its presence starts a round");
        // Every unsettled answer goes through it: a lost status, a lost cancel, and Stop's own call.
        let source = include_str!("mirror.rs");
        let body = |name: &str| { let from = &source[source.find(name).unwrap()..]; &from[..from.find("\n}\n").unwrap()] };
        assert!(body("async fn resume_start(").contains("starts::pause("));
        assert!(body("async fn resume_status(").contains("Asked::Unsettled") && body("async fn resume_cancel(").contains("Cancel::Pending => Asked::Unsettled"));
        assert!(body("async fn cancel_start(").contains("starts::follow_cancel(app, local, &start.start_id)"));
    }

    #[test]
    fn a_start_whose_host_left_the_account_ends_with_a_note() {
        use crate::remote::{socket::MAX_PRESENCE_DEVICES, tests::device};
        let mut inner = Inner { devices: vec![device("me", "Mac", ""), device("host", "Studio", "")], presence: true, ..Default::default() };
        inner.settings.device_id = "me".into();
        // One being stopped, or whose own call still waits, ends too.
        inner.viewer.starts.insert("row".into(), PendingStart { cancelling: true, ..pending("s1", "draft") });
        assert!(left(&inner).is_empty(), "still on the account");
        inner.devices.pop();
        assert_eq!(left(&inner).into_iter().map(|(local, start)| (local, start.start_id)).collect::<Vec<_>>(), [("row".to_string(), "s1".to_string())]);
        // A list that hasn't come yet, is empty, or was cut says nothing.
        inner.presence = false;
        assert!(left(&inner).is_empty());
        inner.presence = true;
        let cut = std::iter::once(device("me", "Mac", "")).chain((1..MAX_PRESENCE_DEVICES).map(|n| device(&format!("d{n}"), "Other", ""))).collect();
        for devices in [Vec::new(), vec![device("other", "Other", "")], cut] {
            inner.devices = devices;
            assert!(left(&inner).is_empty());
        }
        // Every round ends them before it asks about the rest.
        let source = include_str!("mirror.rs");
        assert!(source.contains("    starts::end_left(app);\n    resume_starts(app, &online);"));
    }

    #[test]
    fn a_start_the_host_forgot_says_to_check_there() {
        let forgotten = super::super::start_state(&Ok(json!({"state": "unknown"})));
        assert_eq!(forgotten, super::super::StartState::Failed(LOST_TRACK.into()));
        let (text, reason) = super::super::start_error("dev-unnamed", LOST_TRACK.into());
        assert!(text.ends_with(" can't say how this start ended and may already be working on it. Check there before you send it again."), "{text}");
        assert!(text.ends_with(CHECK_THERE), "a kept row shows it as it is");
        assert_eq!(reason, Some(MAY_HAVE_RUN));
        // An older host, or one that refuses the question, hasn't said how it went either.
        for refused in ["Unknown method.", "Remote control is off on this computer."] {
            assert_eq!(super::super::start_state(&Err(refused.into())), forgotten);
        }
        // A first request the host refuses still fails with the host's reason.
        assert_eq!(super::super::start_error("dev-unnamed", "Unknown method.".into()), ("Unknown method.".into(), None));
    }

    /// Two starts of worktree drafts (one asked about, one whose own call still waits and which is being
    /// stopped) and an upload, when this computer signs out.
    #[tokio::test]
    async fn signing_out_during_a_start_ends_it_and_leaves_no_row() {
        use super::super::{after_start, AfterStart};
        let (state, project) = crate::concurrent_task_tests::test_state();
        let mut inner = Inner { token: Some("t".into()), ..Default::default() };
        let rows = ["s1", "s2"].map(|start_id| {
            let store = state.store.lock().unwrap();
            let mut request = Launch { device: "host".into(), project_id: project.clone(), prompt: "Build it".into(), provider: "claude".into(), model: "sonnet".into(), start_id: Some(start_id.into()), ..Default::default() };
            let (local, created, _) = super::super::commit_row(&mut inner, &store, &mut request, &Default::default()).unwrap();
            assert!(created);
            (local, start_id)
        });
        inner.viewer.starts.get_mut(&rows[0].0).unwrap().busy = false;
        inner.viewer.starts.get_mut(&rows[1].0).unwrap().cancelling = true;
        let upload = inner.viewer.begin_upload("s3", Some("draft".into()));

        assert!(!inner.clear_sign_in(Some("old")) && cut_off(&inner.viewer).is_empty(), "a stale token ends nothing");
        assert!(inner.clear_sign_in(Some("t")));
        let gone = cut_off(&inner.viewer);
        assert_eq!(gone.len(), 2);
        // The upload ends by itself, without a row and without claiming that it may have run.
        assert_eq!(unless_stopped(&upload, std::future::pending::<Result<()>>()).await, Err(CANCELLED.to_string()));
        assert!(inner.viewer.end_upload("s3").is_err() && inner.viewer.starting("draft"), "blocked until its queue is held");
        assert_eq!(inner.viewer.upload_error("s3", CANCELLED.into()), UPLOAD_SIGNED_OUT);
        // Nothing is asked or linked meanwhile, not even by the waiting call's own reply.
        assert!(super::super::ready_starts(&mut inner.viewer, &HashSet::from(["host".to_string()])).is_empty());
        assert_eq!(after_start(&mut inner.viewer, &rows[1].0, "s2", Ok("h1".into())), AfterStart::Settled);

        for (local, start) in gone {
            assert!(inner.viewer.starting(&local), "pending until its row is put back");
            assert!(inner.viewer.claim_end(&local, &start.start_id) && !inner.viewer.claim_end(&local, &start.start_id), "one failure frame");
            assert_eq!(abandon(&state, &local, start.created, &may_have_run("Studio", SIGNED_OUT_MEANWHILE)), std::slice::from_ref(&local));
            assert!(state.store.lock().unwrap().session(&local).is_err(), "no row left");
        }
        assert_eq!(may_have_run("Studio", SIGNED_OUT_MEANWHILE), "Studio was starting this when this computer signed out and may already be working on it. Check there before you send it again.");
        // Every sign-out ends them, after its lock.
        let (remote, relay, mirror) = (include_str!("../remote.rs"), include_str!("relay_connect.rs"), include_str!("mirror.rs"));
        assert!(remote.contains("clear_sign_in(used) {\n        return;\n    }\n    mirror::starts::end_signed_out(app);"));
        for change in ["switch_local(&remote(app), relay, signed_in)?;", "rollback_local(&remote(app), previous);"] {
            assert!(relay.contains(&format!("{change}\n    super::mirror::starts::end_signed_out(app);")), "{change}");
        }
        let ended = &mirror[mirror.find("\nfn end_failed(").unwrap()..];
        assert!(ended.find("claim_end(").unwrap() < ended.find("not_started(").unwrap());
    }

    /// A page that loads later warns about a start that may have run, not about one that plainly failed.
    #[test]
    fn a_start_that_may_have_run_is_not_listed_as_failed() {
        let mut viewer = Viewer::default();
        for id in ["s1", "s2", "s3"] {
            viewer.starts.insert(id.into(), pending(id, id));
        }
        viewer.end("s1", "s1", false, Some(MAY_HAVE_RUN));
        viewer.end("s2", "s2", false, Some(NOT_SAVED));
        viewer.end("s3", "s3", true, None);
        assert_eq!(viewer.starts_reply(), json!({"pending": [], "linked": ["s3"], "failed": ["s2"]}));
        assert!(viewer.starts.is_empty() && !viewer.may_link("s1", "s1"));
    }

    /// [`given_up_text`] promises to keep trying: only the host's word ends it.
    #[tokio::test]
    async fn a_refusal_that_settles_nothing_keeps_the_stop_going() {
        let ask = |cancel: Result<Value>, status: Result<Value>, stop: Result<Value>| {
            move |method: &'static str, _: Value| std::future::ready(match method { "task.cancelStart" => cancel.clone(), "task.startStatus" => status.clone(), _ => stop.clone() })
        };
        let (off, unknown) = (|| Err::<Value, String>("Remote control is off on this computer".into()), || Err::<Value, String>("Unknown method.".into()));
        let (made, done) = (|| Ok(json!({"cancelled": false, "sessionId": "h1"})), || Ok(json!({"state": "done", "sessionId": "h1"})));
        for (replies, round) in [
            ((off(), off(), off()), Round::Again),
            ((unknown(), off(), off()), Round::Again),
            ((unknown(), unknown(), off()), Round::Again),
            ((unknown(), done(), off()), Round::Again),
            ((made(), off(), off()), Round::Again),
            ((made(), off(), Err("Agent has stopped.".into())), Round::Again),
            ((made(), off(), Err(crate::storage::SESSION_NOT_FOUND.into())), Round::Over),
            ((made(), off(), Ok(json!({}))), Round::Over),
            ((Ok(json!({"cancelled": true})), off(), off()), Round::Over),
            // Only a host that still had the start can say that no task was made.
            ((Ok(json!({"cancelled": true})), Ok(json!({"state": "unknown"})), off()), Round::Over),
            ((Ok(json!({"cancelled": true})), Ok(json!({"state": "running"})), off()), Round::Unmade),
            ((made(), Ok(json!({"state": "running"})), Ok(json!({}))), Round::Over),
            ((unknown(), Ok(json!({"state": "failed", "error": "x"})), off()), Round::Over),
            ((unknown(), Ok(json!({"state": "unknown"})), off()), Round::Over),
        ] {
            let shown = format!("{replies:?}");
            assert_eq!(stop_round("s1", ask(replies.0, replies.1, replies.2)).await, round, "{shown}");
        }
    }

    #[test]
    fn giving_up_a_stop_ends_the_start_and_keeps_telling_the_host() {
        let mut viewer = Viewer::default();
        viewer.starts.insert("copy".into(), pending("s1", "draft"));
        assert!(viewer.give_up("draft", Some("s1")).is_none(), "only one the user stopped");
        viewer.starts.get_mut("copy").unwrap().cancelling = true;
        let (row, start) = viewer.give_up("draft", Some("s1")).unwrap();
        assert_eq!((row.as_str(), start.start_id.as_str()), ("copy", "s1"));
        let online = |id: &str| HashSet::from([id.to_string()]);
        assert!(viewer.ready_given_up(&online("other")).is_empty(), "its host is still away");
        assert_eq!(viewer.ready_given_up(&online("host")), [("s1".to_string(), "host".to_string())]);
        assert!(viewer.ready_given_up(&online("host")).is_empty(), "one call at a time");
        assert_eq!(given_up_text("Studio"), "Studio has not confirmed the stop and may already be working on it. PandaCode keeps trying to stop it until nothing is left to stop there, you quit PandaCode or sign out. Check there before you send it again.");
        assert!(given_up_text("Studio").ends_with(CHECK_THERE), "a kept row shows it as it is");
        assert!(include_str!("mirror.rs").contains("    resume_starts(app, &online);\n    starts::stop_given_up(app, &online);"));
    }

    #[tokio::test]
    async fn a_started_task_that_cannot_be_linked_is_stopped_on_its_host() {
        let refused = || Err::<Value, String>(client::TIMED_OUT.into());
        for (failures, stopped, tries, stops) in [(0, Ok(json!({})), 1, 0), (2, Ok(json!({})), 3, 0), (99, Ok(json!({})), LINK_TRIES, 1), (99, refused(), LINK_TRIES, 1), (99, Err(crate::storage::SESSION_NOT_FOUND.to_string()), LINK_TRIES, 1)] {
            let calls = RefCell::new(Vec::new());
            let link = || {
                calls.borrow_mut().push("link");
                if calls.borrow().len() > failures { Ok(()) } else { Err("disk full".to_string()) }
            };
            let stop = || {
                calls.borrow_mut().push("stop");
                std::future::ready(stopped.clone())
            };
            let linked = link_or_stop("AX42", link, Duration::ZERO, stop).await;
            let expected = [vec!["link"; tries as usize], vec!["stop"; stops]].concat();
            assert_eq!(*calls.borrow(), expected);
            match (linked, failures, stopped.as_ref().err().map(String::as_str)) {
                (Linked::Saved, 0 | 2, _) => {}
                // Not confirmed: no Retry yet, the start stays pending.
                (Linked::Running(text), 99, Some(client::TIMED_OUT)) => assert!(text.starts_with("The task started on AX42, but this computer could not save it (disk full), and AX42 has not confirmed"), "{text}"),
                (Linked::Stopped(text), 99, _) => {
                    assert_eq!(text, "The task started on AX42, but this computer could not save it (disk full), so it was stopped there.");
                    assert_eq!(failed_frame("host", "s1", &text, Some(NOT_SAVED))["reason"], "not_saved");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    /// `s1` was stopped and given up on, then its row `D` sent again as `s2`, which is being stopped too.
    fn sent_again(row: &str) -> (Viewer, PendingStart) {
        let mut viewer = Viewer::default();
        viewer.starts.insert(row.into(), PendingStart { cancelling: true, created: false, ..pending("s1", row) });
        let (_, old) = viewer.give_up(row, Some("s1")).unwrap();
        assert!(viewer.claim_end(row, "s1"));
        viewer.ended.insert("s1".into(), false);
        viewer.starts.insert(row.into(), PendingStart { cancelling: true, created: false, ..pending("s2", row) });
        (viewer, old)
    }

    #[test]
    fn a_late_cancel_answer_never_touches_a_newer_start_of_its_row() {
        for (outcome, settled) in [
            (Cancel::Cancelled, Settle::Over),
            (Cancel::Started("h1".into()), Settle::StopThere),
            (Cancel::Refused("Off.".into()), Settle::Refused("Off.".into())),
        ] {
            let (mut viewer, _) = sent_again("D");
            assert_eq!(settle(&mut viewer, "D", "s1", outcome, true), settled);
            let newer = viewer.open_start("D").expect("still starting");
            assert_eq!((newer.start_id.as_str(), newer.cancelling), ("s2", true), "{settled:?}");
        }
        // Its own answers do settle it.
        let own = |outcome| { let (mut viewer, _) = sent_again("D"); (settle(&mut viewer, "D", "s2", outcome, true), viewer.starts["D"].cancelling) };
        assert_eq!(own(Cancel::Cancelled), (Settle::End, true));
        assert_eq!(own(Cancel::Started("h2".into())), (Settle::Link("h2".into()), true));
        assert_eq!(own(Cancel::Refused("Off.".into())), (Settle::Refused("Off.".into()), false));
        // One its own reply linked meanwhile is the row to stop.
        let (mut viewer, _) = sent_again("D");
        viewer.starts.clear();
        viewer.ended.insert("s2".into(), true);
        assert_eq!(settle(&mut viewer, "D", "s2", Cancel::Started("h2".into()), true), Settle::AlreadyLinked);
    }

    /// Background cancel loops (`resume_cancel` and `cancel_until_heard`) keep `cancelling = true`
    /// on `Cancel::Refused`, stay retryable, and never silently drop Stop or break `Viewer::give_up`.
    #[test]
    fn background_cancel_refusal_keeps_cancelling_and_retries() {
        use super::super::{resume_cancel_outcome, Asked};

        // 1. Synchronous IPC (`clear_on_refusal = true`) clears `cancelling` on refusal.
        let mut sync_viewer = Viewer::default();
        sync_viewer.starts.insert("row".into(), PendingStart { cancelling: true, ..pending("s1", "draft") });
        assert_eq!(settle(&mut sync_viewer, "row", "s1", Cancel::Refused("Off.".into()), true), Settle::Refused("Off.".into()));
        assert!(!sync_viewer.starts["row"].cancelling);

        // 2. Background cancel loop (`clear_on_refusal = false`) preserves `cancelling = true`.
        let mut bg_viewer = Viewer::default();
        bg_viewer.starts.insert("row".into(), PendingStart { cancelling: true, ..pending("s1", "draft") });
        assert_eq!(settle(&mut bg_viewer, "row", "s1", Cancel::Refused("Off.".into()), false), Settle::Refused("Off.".into()));
        assert!(bg_viewer.starts["row"].cancelling, "refusal in background must not drop Stop");
        // If the task completes and links later, Viewer::end still sees `cancelling == true` and stops it.
        let mut end_viewer = Viewer::default();
        end_viewer.starts.insert("row".into(), bg_viewer.starts["row"].clone());
        assert!(end_viewer.end("row", "s1", true, None), "completed task is still stopped");
        // And Viewer::give_up still matches so "Get my prompt back" is never broken.
        let (row, start) = bg_viewer.give_up("draft", Some("s1")).expect("give_up still matches after refusal");
        assert_eq!((row.as_str(), start.start_id.as_str()), ("row", "s1"));

        // 3. Both background loop decision helpers treat refusal as retryable, never silent exit / Follow.
        assert_eq!(resume_cancel_outcome(&Err("Off.".into())), Asked::Unsettled);
        assert_eq!(resume_cancel_outcome(&Ok(json!({"cancelled": false, "pending": true}))), Asked::Unsettled);
        assert_eq!(resume_cancel_outcome(&Ok(json!({"cancelled": true}))), Asked::Ended);
        assert_eq!(cancel_loop_action(Err("Off.".into())), CancelLoopAction::RetryRefused("Off.".into()));
        assert_eq!(cancel_loop_action(Ok(json!({"cancelled": false, "pending": true}))), CancelLoopAction::Retry);
        assert_eq!(cancel_loop_action(Ok(json!({"cancelled": true}))), CancelLoopAction::Done);

        // 4. Wiring check: synchronous `cancel_start` clears on refusal; background loops do not.
        let mirror = include_str!("mirror.rs");
        fn body<'a>(src: &'a str, name: &str) -> &'a str {
            let from = &src[src.find(name).unwrap()..];
            &from[..from.find("\n}\n").unwrap()]
        }
        assert!(body(mirror, "async fn cancel_start(").contains("settle_cancel(app, state, local, &start, outcome, thread, true)"));
        assert!(body(mirror, "async fn resume_cancel(").contains("settle_cancel(app, &app.state::<AppState>(), local, start, outcome, true, false)"));
        assert!(body(include_str!("mirror_starts.rs"), "async fn cancel_until_heard(").contains("settle_cancel(&app, &app.state::<AppState>(), &local, &start, outcome, true, false)"));
    }

    #[test]
    fn viewer_links_only_an_active_pending_start_for_its_draft_and_mirror() {
        let mut viewer = Viewer::default();
        viewer.starts.insert("mirror".into(), pending("s1", "draft"));
        assert!(viewer.links("draft", "mirror"));
        assert!(!viewer.links("other", "mirror"));
        assert!(!viewer.links("draft", "other"));
        viewer.starts.get_mut("mirror").unwrap().ending = true;
        assert!(!viewer.links("draft", "mirror"), "ending start no longer links");
    }

    /// The task of the start that was replaced is stopped on its host until that is confirmed, by one caller.
    #[test]
    fn a_replaced_start_is_stopped_on_its_host() {
        let online = HashSet::from(["host".to_string()]);
        let (mut viewer, old) = sent_again("D");
        assert!(viewer.stop_later(&old) && !viewer.stop_later(&old), "one call at a time");
        assert!(viewer.ready_given_up(&online).is_empty(), "under way");
        // Also when nothing noted it before.
        viewer.given_up.clear();
        assert!(viewer.stop_later(&old));
        viewer.given_up.get_mut("s1").unwrap().busy = false;
        assert_eq!(viewer.ready_given_up(&online), [("s1".to_string(), "host".to_string())]);
    }

    /// `task.startStatus` says a start is done after its row was sent again: the row waits for the newer one.
    #[test]
    fn a_late_status_answer_never_links_a_newer_start_of_its_row() {
        let (state, project) = crate::concurrent_task_tests::test_state();
        let row = {
            let store = state.store.lock().unwrap();
            let row = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            store.db.execute("UPDATE sessions SET remote_device='host',status='running',draft=0 WHERE id=?1", [&row]).unwrap();
            row
        };
        let (mut viewer, old) = sent_again(&row);
        assert!(!viewer.may_link(&row, "s1") && viewer.may_link(&row, "s2"));
        assert!(attach_own(&mut viewer, &state, &row, &old, "h1").is_err());
        assert!(!state.store.lock().unwrap().start_linked(&row).unwrap());
        // Nor does its round go on with the newer start's calls.
        let mut inner = Inner { viewer, ..Default::default() };
        assert_eq!(pause(&mut inner, &row, "s1", false, 0, Duration::from_secs(60)), None);
        assert!(inner.viewer.starts[&row].busy);
        let newer = inner.viewer.starts[&row].clone();
        attach_own(&mut inner.viewer, &state, &row, &newer, "h2").unwrap();
        // It ended with the link, under one lock: a give-up or a sign-out after it can't hand its prompt back.
        assert!(inner.viewer.give_up(&row, Some("s2")).is_none() && !inner.viewer.claim_end(&row, "s2"), "running there");
        assert!(cut_off(&inner.viewer.signed_out()).is_empty());
        assert_eq!(super::super::of(&state.store.lock().unwrap(), &row).unwrap().unwrap().session, "h2");
    }

    /// A link moves the draft's follow-ups with it, or changes nothing.
    #[test]
    fn a_link_and_its_follow_ups_move_together() {
        let (state, project) = crate::concurrent_task_tests::test_state();
        let (draft, local) = {
            let store = state.store.lock().unwrap();
            let draft = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            let local = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
            store.db.execute("UPDATE sessions SET remote_device='host',status='running' WHERE id=?1", [&local]).unwrap();
            for text in ["one", "two"] {
                crate::message_queue::add(&store, &draft, text, &json!([])).unwrap();
            }
            store.db.execute_batch("CREATE TRIGGER refuse BEFORE UPDATE ON queued_messages WHEN OLD.text='two' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
            (draft, local)
        };
        assert!(attach(&state, &local, "h1", Some(&draft)).unwrap_err().contains("injected"));
        {
            let store = state.store.lock().unwrap();
            assert!(!store.start_linked(&local).unwrap() && queued(&store, &local).is_empty());
            assert_eq!(queued(&store, &draft), ["one", "two"]);
            store.db.execute_batch("DROP TRIGGER refuse;").unwrap();
        }
        attach(&state, &local, "h1", Some(&draft)).unwrap();
        let store = state.store.lock().unwrap();
        assert!(store.start_linked(&local).unwrap() && queued(&store, &draft).is_empty() && sweep::has_queue(&store, &local));
        assert_eq!(queued(&store, &local), ["one", "two"]);
        // A row that was put back meanwhile is not a mirror: the caller stops the host task.
        assert!(link(&store, &draft, "h2").is_err() && link(&store, "gone", "h2").is_err());
        drop(store);
        assert!(abandon(&state, &local, true, "late").is_empty());
    }
}
