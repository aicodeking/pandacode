//! The viewer's start path against the host's real `task.start`, `task.startStatus` and
//! `task.cancelStart` logic, each on its own in-memory `Store`, with JSON parsed as the wire
//! delivers it (docs/machine-orchestration.md). Frames pass by function call: there is no
//! `tauri::AppHandle` here, so sockets, emitted events, subscribe rounds and the git steps of a
//! start are not run. `remote::bench::live_two_computers` covers those on real computers.
use super::config::{Access, Link};
use super::mirror::{self, AfterStart, Cancel, Launch, Reconcile, StartState};
use super::{client, crypto, host, orchestrate, socket, start, tests::device, Inner};
use crate::{message_queue, storage::Store};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

const VIEWER: &str = "me";

struct Viewer {
    store: Store,
    inner: Inner,
    project: String,
    parent: String,
}

fn viewer() -> Viewer {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap().id;
    let parent = store.create_session(&project, "claude", "sonnet", "full").unwrap().id;
    let key = crypto::public_key(&crypto::generate());
    let mut inner = Inner { devices: vec![device(VIEWER, "This Mac", &key), device("studio", "ProMini", &key)], token: Some("t".into()), ..Default::default() };
    inner.settings.device_id = VIEWER.into();
    inner.settings.orchestration = true;
    inner.settings.links.insert("studio".into(), Link { access: Access::Ask, at: 1, key, name: String::new() });
    Viewer { store, inner, project, parent }
}

/// `mirror::commit` from its row on: the mirror, the child and the `task.start` params.
fn launch(viewer: &mut Viewer) -> (String, Value) {
    let mut request = Launch { device: "studio".into(), project_id: viewer.project.clone(), prompt: "Run the tests".into(), provider: "codex".into(), model: "default".into(), worktree: true, parent: Some(viewer.parent.clone()), title: Some("Linux tests".into()), ..Default::default() };
    let (local, created, start_id) = mirror::commit_row(&mut viewer.inner, &viewer.store, &mut request, &Arc::new(Notify::new())).unwrap();
    assert!(created);
    assert_eq!(start_id, local, "a machine thread's start goes by its own id");
    (local.clone(), mirror::start_body(request, "orbit-labs/orbit", Some("main"), Some(&local), &[]))
}

struct HostComputer {
    store: Arc<Mutex<Store>>,
    project: String,
}

fn host_computer() -> HostComputer {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap().id;
    HostComputer { store: Arc::new(Mutex::new(store)), project }
}

impl HostComputer {
    fn tasks(&self) -> i64 {
        self.store.lock().unwrap().db.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap()
    }

    /// Ends the host task's turn with a final reply.
    fn run_ends(&self, session: &str, reply: &str) {
        let store = self.store.lock().unwrap();
        store.message(session, "assistant", reply).unwrap();
        store.finish_task_turn(session, true, false).unwrap();
    }
}

/// Where a start waits for the test, to see what the viewer does meanwhile.
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// Still cloning: a cancel stops it.
    BeforeCommit,
    /// Committed to making its task: a cancel is too late.
    AfterCommit,
}

struct Gate {
    at: At,
    reached: Notify,
    open: Notify,
}

impl Gate {
    fn new(at: At) -> Arc<Self> {
        Arc::new(Self { at, reached: Notify::new(), open: Notify::new() })
    }

    async fn pass(&self, at: At) {
        if self.at == at {
            self.reached.notify_one();
            self.open.notified().await;
        }
    }
}

/// `task.start` on the host: parsed from the wire params and run once per `startId`. What
/// `start::run_cancellable` does between its checks (finding, cloning, git) is what's left out.
fn task_start(computer: &HostComputer, params: &Value, gate: Option<Arc<Gate>>) -> tokio::task::JoinHandle<crate::Result<Value>> {
    let host::Call::Start(request) = host::parse(true, "task.start", params).unwrap() else { panic!("not a start") };
    let (store, project) = (computer.store.clone(), computer.project.clone());
    let id = request.start_id.clone().expect("a start id");
    tokio::spawn(async move {
        host::start_keyed(VIEWER, &id, move |cancel| async move {
            if let Some(gate) = &gate {
                gate.pass(At::BeforeCommit).await;
            }
            cancel.commit()?;
            if let Some(gate) = &gate {
                gate.pass(At::AfterCommit).await;
            }
            let store = store.lock().map_err(|e| e.to_string())?;
            let task = start::create_task(&store, &project, &request)?;
            store.begin_task_turn(&task.id, &request.prompt)?;
            Ok(json!({"sessionId": task.id}))
        })
        .await
    })
}

/// A `task.messages` request through the host's parser and pages, into the viewer's copy.
fn copy_messages(viewer: &Viewer, computer: &HostComputer, session: &str, local: &str) {
    let params = json!({"sessionId": session, "tail": true, "limit": mirror::TAIL_PAGE, "budget": mirror::TAIL_BUDGET});
    let host::Call::Messages { session_id, page, budget } = host::parse(true, "task.messages", &params).unwrap() else { panic!("not a page") };
    let rows = host::read_page(&computer.store.lock().unwrap().db, &session_id, page).unwrap();
    mirror::store_first(&viewer.store, local, 0, &host::fit_page(rows, budget)).unwrap();
}

fn status(store: &Store, id: &str) -> String {
    store.session(id).unwrap().status
}

fn linked_session(viewer: &mut Viewer, local: &str, reply: crate::Result<Value>) -> (String, bool) {
    let started = reply.and_then(|reply| mirror::started_session(&reply));
    match mirror::after_start(&mut viewer.inner.viewer, local, local, started) {
        AfterStart::Link(session) => {
            mirror::link(&viewer.store, local, &session).unwrap();
            let stop_now = viewer.inner.viewer.starts.remove(local).is_some_and(|start| start.cancelling);
            (session, stop_now)
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_makes_the_host_task_and_its_end_wakes_the_parent() {
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    assert_eq!(status(&viewer.store, &local), "running");
    assert!(mirror::of(&viewer.store, &local).unwrap_err().contains("still starting"));

    let reply = task_start(&computer, &params, None).await.unwrap();
    let (session, stop_now) = linked_session(&mut viewer, &local, reply);
    assert!(!stop_now);
    assert!(!viewer.inner.viewer.starts.contains_key(&local));
    assert_eq!(mirror::of(&viewer.store, &local).unwrap().unwrap().session, session);
    {
        let store = computer.store.lock().unwrap();
        let task = store.session(&session).unwrap();
        assert_eq!((task.provider.as_str(), task.mode.as_str(), task.status.as_str()), ("codex", "ask", "running"), "a full parent over an ask link gets an ask thread");
        assert!(store.messages(&session, None).unwrap().iter().any(|m| m.content == "Run the tests"));
    }
    assert_eq!(orchestrate::claim(&viewer.store, &viewer.parent).unwrap(), None, "its thread still runs");

    computer.run_ends(&session, "All green.");
    let ended = computer.store.lock().unwrap().session(&session).unwrap().status;
    assert_eq!(mirror::reconcile("running", &ended), Reconcile::Ended { successful: true, stopped: false }, "a subscribe's snapshot ends it as `run.finished` does");
    copy_messages(&viewer, &computer, &session, &local);
    assert!(mirror::finish_once(&viewer.store, &local, true, false).unwrap());
    assert!(!mirror::finish_once(&viewer.store, &local, true, false).unwrap(), "ended once");

    let (message, ids) = orchestrate::claim(&viewer.store, &viewer.parent).unwrap().expect("the parent's wake is due");
    assert_eq!(ids, vec![local]);
    assert!(message.contains("\"Linux tests\"") && message.contains("All green."), "{message}");
    viewer.store.begin_task_turn_reporting(&viewer.parent, &message, Some(crate::architect::internal_turns::CoordinationKind::MachineThreads), &ids).unwrap();
    viewer.store.finish_task_turn(&viewer.parent, true, false).unwrap();
    assert_eq!(orchestrate::claim(&viewer.store, &viewer.parent).unwrap(), None, "reported once");
}

/// `cancel_start`'s first half: marked cancelling, the thread's turn ends here at once.
fn stop_starting(viewer: &mut Viewer, local: &str) {
    viewer.inner.viewer.starts.get_mut(local).unwrap().cancelling = true;
    assert!(mirror::finish_once(&viewer.store, local, false, true).unwrap());
    assert_eq!(status(&viewer.store, local), "interrupted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_cloning_cancels_the_start_and_leaves_the_thread_stopped() {
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    let gate = Gate::new(At::BeforeCommit);
    let running = task_start(&computer, &params, Some(gate.clone()));
    // The host saw the start before it hears of the stop.
    gate.reached.notified().await;
    stop_starting(&mut viewer, &local);
    let reply = host::cancel_start_of(VIEWER, &local);
    assert_eq!(mirror::cancel_outcome(&reply), Cancel::Cancelled);
    assert_eq!(mirror::record_not_started(&viewer.store, &local, start::CANCELLED), Ok(false));
    gate.open.notify_one();
    assert_eq!(running.await.unwrap(), Err(start::CANCELLED.to_string()), "its caller hears at once");
    assert_eq!(computer.tasks(), 0, "the host never made a task");
    assert_eq!(status(&viewer.store, &local), "interrupted", "stopped, not an error or deleted");
    assert_eq!(host::start_status_of(VIEWER, &local)["state"], "failed");
    // Its late reply changes nothing.
    assert!(matches!(mirror::after_start(&mut viewer.inner.viewer, &local, &local, Err(start::CANCELLED.to_string())), AfterStart::Failed(_)));
    assert_eq!(mirror::record_not_started(&viewer.store, &local, start::CANCELLED), Ok(false));
    assert!(viewer.store.messages(&local, None).unwrap().is_empty(), "no error reply");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_too_late_to_cancel_links_the_task_and_stops_it_there() {
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    let gate = Gate::new(At::AfterCommit);
    let making = task_start(&computer, &params, Some(gate.clone()));
    gate.reached.notified().await;
    // Past the host's commit, a cancel is refused: `pending` until the task exists.
    assert_eq!(mirror::cancel_outcome(&host::cancel_start_of(VIEWER, &local)), Cancel::TooLate);
    stop_starting(&mut viewer, &local);
    gate.open.notify_one();
    let (session, stop_now) = linked_session(&mut viewer, &local, making.await.unwrap());
    assert!(stop_now, "whoever links it stops it there");
    assert_eq!(computer.tasks(), 1);
    assert_eq!(mirror::of(&viewer.store, &local).unwrap().unwrap().session, session);
    // Past the start's end, a cancel names the task.
    assert_eq!(mirror::cancel_outcome(&host::cancel_start_of(VIEWER, &local)), Cancel::Started(session));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_reply_is_recovered_by_asking_how_the_start_went() {
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    let gate = Gate::new(At::AfterCommit);
    let running = task_start(&computer, &params, Some(gate.clone()));
    // The call times out here; the host goes on.
    let lost = mirror::after_start(&mut viewer.inner.viewer, &local, &local, Err(client::TIMED_OUT.to_string()));
    assert_eq!(lost, AfterStart::Lost);
    assert!(!viewer.inner.viewer.starts[&local].busy, "the next subscribe round may ask");
    assert_eq!(status(&viewer.store, &local), "running");
    gate.reached.notified().await;
    assert_eq!(mirror::start_state(&Ok(host::start_status_of(VIEWER, &local))), StartState::Running);
    assert_eq!(host::start_status_of("another-device", &local)["state"], "unknown", "only the device that asked");
    gate.open.notify_one();
    let session = running.await.unwrap().unwrap()["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(mirror::start_state(&Ok(host::start_status_of(VIEWER, &local))), StartState::Done(session.clone(), None));
    // A repeated `task.start` under that id returns the same task and makes no other.
    assert_eq!(task_start(&computer, &params, None).await.unwrap().unwrap()["sessionId"], session.as_str());
    assert_eq!(computer.tasks(), 1);
    viewer.inner.viewer.starts.remove(&local);
    mirror::link(&viewer.store, &local, &session).unwrap();
    assert_eq!(mirror::of(&viewer.store, &local).unwrap().unwrap().session, session);
}

/// One resume round for the start of `local`, whose host is listed online: `task.startStatus` goes to
/// the outbox and, if it got there, the host answers.
fn resume_round(viewer: &mut Viewer, local: &str) {
    let online = std::collections::HashSet::from(["studio".to_string()]);
    assert_eq!(mirror::ready_starts(&mut viewer.inner.viewer, &online), [(local.to_owned(), local.to_owned())], "a round asks about it");
    let reply = socket::queue_frame(&viewer.inner, "task.startStatus".into()).map(|()| host::start_status_of(VIEWER, local));
    match mirror::start_state(&reply) {
        StartState::Unreachable => {
            let wait = mirror::starts::pause(&mut viewer.inner, local, local, false, 0, std::time::Duration::from_secs(60));
            assert_eq!(wait.is_some(), viewer.inner.connected, "without a socket it waits for the reconnect instead of asking on");
        }
        StartState::Done(session, _) => {
            mirror::link(&viewer.store, local, &session).unwrap();
            viewer.inner.viewer.starts.remove(local);
        }
        StartState::Failed(error) => {
            mirror::record_not_started(&viewer.store, local, &error).unwrap();
            viewer.inner.viewer.starts.remove(local);
        }
        StartState::Running => panic!("the host was let finish first"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_survives_this_computers_own_disconnect() {
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    let gate = Gate::new(At::AfterCommit);
    let running = task_start(&computer, &params, Some(gate.clone()));
    gate.reached.notified().await;
    // This computer's socket drops: the reply is lost, and presence still says the host is online.
    (viewer.inner.outbox, viewer.inner.connected) = (None, false);
    assert_eq!(mirror::after_start(&mut viewer.inner.viewer, &local, &local, Err(client::LOST.to_string())), AfterStart::Lost);
    assert!(viewer.inner.devices.iter().any(|d| d.id == "studio" && d.online));
    resume_round(&mut viewer, &local);
    assert!(viewer.inner.viewer.starts.contains_key(&local), "the start is kept");
    assert_eq!(status(&viewer.store, &local), "running");
    assert!(viewer.store.messages(&local, None).unwrap().is_empty(), "no error is shown");

    // Reconnected; the host has finished making its task.
    let (outbox, _frames) = tokio::sync::mpsc::channel(8);
    (viewer.inner.outbox, viewer.inner.connected) = (Some(outbox), true);
    gate.open.notify_one();
    let session = running.await.unwrap().unwrap()["sessionId"].as_str().unwrap().to_owned();
    resume_round(&mut viewer, &local);
    assert_eq!(mirror::of(&viewer.store, &local).unwrap().unwrap().session, session, "linked to the first task");
    assert!(!viewer.inner.viewer.starts.contains_key(&local));
    assert_eq!(computer.tasks(), 1, "and no other was made");
}

/// Delivers the mirror's next queued message as the window and the headless queue do: taken, sent under
/// its send id, run by the host's own once-per-send. A `lost` reply puts the entry back.
async fn deliver_next(viewer: &Viewer, computer: &HostComputer, local: &str, lost: bool) {
    let next = message_queue::list(&viewer.store, Some(local)).unwrap().remove(0);
    let entry = message_queue::take(&viewer.store, &next.id).unwrap();
    let queued = message_queue::entry_send_id(&entry);
    assert_eq!(crate::turn_origin::taken_digest(&entry.id).map(|digest| message_queue::send_id(&entry.id, digest)), Some(queued.clone()), "the window's send names the same one");
    let params = json!({"sessionId": mirror::of(&viewer.store, local).unwrap().unwrap().session, "text": entry.text, "imageIds": [], "sendId": mirror::sends::next_id(&queued)});
    let host::Call::Send { session_id, text, send_id, .. } = host::parse(true, "task.send", &params).unwrap() else { panic!("not a send") };
    host::once_per_send(host::send_key(VIEWER, &session_id, send_id.as_deref()), async {
        computer.store.lock().unwrap().message(&session_id, "user", &text).unwrap();
        Ok(json!({"queued": false}))
    })
    .await
    .unwrap();
    assert!(!mirror::sends::note(&queued, lost.then_some(client::LOST)) || !lost);
    if lost {
        message_queue::restore(&viewer.store, &entry).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_message_whose_reply_was_lost_runs_once_there() {
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    let reply = task_start(&computer, &params, None).await.unwrap();
    let (session, _) = linked_session(&mut viewer, &local, reply);
    let prompts = |text: &str| computer.store.lock().unwrap().messages(&session, None).unwrap().iter().filter(|m| m.role == "user" && m.content == text).count();
    // Two entries with the same words are two messages.
    for _ in 0..2 {
        message_queue::add(&viewer.store, &local, "Then deploy it", &json!([])).unwrap();
    }
    deliver_next(&viewer, &computer, &local, true).await;
    assert_eq!(message_queue::list(&viewer.store, Some(&local)).unwrap().len(), 2, "back in its queue");
    deliver_next(&viewer, &computer, &local, false).await;
    assert_eq!(prompts("Then deploy it"), 1, "the retry runs nothing");
    // Edited after a lost reply, it is another message: the edit is not swallowed.
    deliver_next(&viewer, &computer, &local, true).await;
    assert_eq!(prompts("Then deploy it"), 2, "the second entry is its own");
    let entry = message_queue::list(&viewer.store, Some(&local)).unwrap().remove(0);
    message_queue::update(&viewer.store, &entry.id, "Then deploy it twice", &json!([]), crate::turn_origin::Origin::Unattended).unwrap();
    deliver_next(&viewer, &computer, &local, false).await;
    assert_eq!((prompts("Then deploy it"), prompts("Then deploy it twice")), (2, 1));
    // The real sends take the same way.
    let squash = |source: &str| source.split_whitespace().collect::<String>();
    assert!(squash(include_str!("../headless.rs")).contains("Some(message_queue::entry_send_id(&entry)),)"));
    assert!(squash(include_str!("../turn_launch.rs")).contains("message_queue::send_id(id,crate::turn_origin::taken_digest(id)?)"));
    assert!(squash(include_str!("mirror.rs")).contains("sends::route_once(app,state,local,\"task.send\",json!({\"text\":text,\"imageIds\":image_ids}),queued)"));
}

/// A host's definite error ends the id (it may answer the same for an hour); a lost reply never does.
#[test]
fn a_send_id_changes_only_after_the_host_refused_it() {
    let id = "entry-refused.0";
    assert!(!mirror::sends::note(id, Some(client::TIMED_OUT)) && !mirror::sends::note(id, Some(socket::OFFLINE)));
    assert_eq!(mirror::sends::next_id(id), id);
    assert!(mirror::sends::note(id, None), "it went through after a lost reply: the mirror asks how the task stands");
    assert!(!mirror::sends::note(id, Some("Claude Code is not installed.")));
    assert_eq!(mirror::sends::next_id(id), "entry-refused.0.1");
    assert!(!mirror::sends::note(id, None));
    assert_eq!(mirror::sends::next_id(id), id, "forgotten once delivered");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_the_user_gave_up_on_is_stopped_when_its_host_is_back() {
    use mirror::starts::Round;
    let (mut viewer, computer) = (viewer(), host_computer());
    let (local, params) = launch(&mut viewer);
    let stops = Mutex::new(Vec::new());
    let ask = |method: &'static str, params: Value| {
        let start_id = params["startId"].as_str().unwrap_or_default();
        std::future::ready(match method {
            "task.cancelStart" => host::cancel_start_of(VIEWER, start_id),
            "task.startStatus" => Ok(host::start_status_of(VIEWER, start_id)),
            "task.stop" => {
                stops.lock().unwrap().push(params["sessionId"].as_str().unwrap().to_owned());
                Ok(json!({}))
            }
            other => panic!("{other}"),
        })
    };
    // Away, or still making the task: it is asked again.
    assert_eq!(mirror::starts::stop_round(&local, |_, _| std::future::ready(Err(socket::OFFLINE.to_string()))).await, Round::Again);
    let gate = Gate::new(At::AfterCommit);
    let making = task_start(&computer, &params, Some(gate.clone()));
    gate.reached.notified().await;
    assert_eq!(mirror::starts::stop_round(&local, ask).await, Round::Again);
    gate.open.notify_one();
    let session = making.await.unwrap().unwrap()["sessionId"].as_str().unwrap().to_owned();
    assert!(stops.lock().unwrap().is_empty());
    assert_eq!(mirror::starts::stop_round(&local, ask).await, Round::Over);
    // An older host can't cancel, but can say which task to stop.
    let older = |method: &'static str, params: Value| if method == "task.cancelStart" { std::future::ready(Err("Unknown method.".to_string())) } else { ask(method, params) };
    assert_eq!(mirror::starts::stop_round(&local, older).await, Round::Over);
    assert_eq!(*stops.lock().unwrap(), [session.clone(), session]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_the_host_lost_fails_the_thread_and_reports_it() {
    let mut viewer = viewer();
    let (local, _) = launch(&mut viewer);
    // The host restarted and never heard of it; it asks for an id it has no record of.
    let state = mirror::start_state(&Ok(host::start_status_of(VIEWER, &local)));
    let StartState::Failed(error) = state else { panic!("{state:?}") };
    assert_eq!(mirror::record_not_started(&viewer.store, &local, &error), Ok(false));
    assert_eq!(status(&viewer.store, &local), "error");
    let (message, ids) = orchestrate::claim(&viewer.store, &viewer.parent).unwrap().expect("reported like one that finished");
    assert_eq!(ids, vec![local]);
    assert!(message.contains("could not start on the other computer"), "{message}");
    // An unreachable host is not a failure: it is asked again when it is back.
    assert_eq!(mirror::start_state(&Err(super::socket::OFFLINE.to_string())), StartState::Unreachable);
}
