#[test]
fn withdrawn_approvals_leave_the_bot_conversation() {
    let session = "withdrawn-approvals-session";
    super::pending().lock().unwrap().insert(
        session.into(),
        vec![
            PendingApproval {
                number: 1,
                request_id: "run:1".into(),
                text: "Run `ls`".into(),
                design_approval_required: false,
                session_id: session.into(),
            },
            PendingApproval {
                number: 2,
                request_id: "run:2".into(),
                text: "Run `pwd`".into(),
                design_approval_required: false,
                session_id: session.into(),
            },
        ],
    );
    super::approvals_withdrawn(session, &["run:1".to_string()]);
    assert_eq!(super::pending().lock().unwrap().get(session).map(Vec::len), Some(1));
    super::approvals_withdrawn(session, &["run:2".to_string()]);
    assert!(!super::pending().lock().unwrap().contains_key(session), "no longer waiting");
}

use super::*;
use super::super::shared_channels;

#[test]
fn queued_attachments_reach_the_prompt() {
    let (context, images) = queued_prompt(&json!([
        {"kind":"image","id":"img-1","name":"shot.png","width":10,"height":20},
        {"kind":"document","name":"a.md","path":"/a.md","text":"hello"},
        {"kind":"folder","path":"/src","listing":"main.rs"},
        {"kind":"path","path":"lib.rs"}
    ]));
    assert_eq!(images, ["img-1"]);
    for part in ["Attached image: shot.png (10 × 20)", "Document context: a.md", "hello", "Folder context: /src", "main.rs", "File: lib.rs"] {
        assert!(context.contains(part), "{part} missing from {context}");
    }
    assert_eq!(queued_prompt(&json!([])), (String::new(), vec![]));
}

fn bot(while_working: &str) -> Bot {
    Bot {
        id: "bot".into(), name: "Scout".into(), role: String::new(), instructions: String::new(), goals: String::new(), avatar: String::new(),
        project_id: "project".into(), provider: "claude".into(), model: "sonnet".into(), mode: "ask".into(), heartbeat_minutes: 0,
        next_heartbeat_at: None, paused: false, memory_version: 0, notify_channel_id: None, notify_thread: None, created_at: 0, updated_at: 0,
        color: String::new(), reasoning_effort: String::new(), backup_models: Vec::new(), fallback_mode: "ask".into(), notify: true,
        while_working: while_working.into(), show_plan: false, soul: String::new(), skills: Vec::new(), mcp: Vec::new(),
    }
}

#[test]
fn busy_steering_obeys_the_bot_setting_without_losing_images() {
    assert!(steer_while_busy(&bot("steer"), &[], "desktop"));
    assert!(!steer_while_busy(&bot("queue"), &[], "desktop"));
    assert!(!steer_while_busy(&bot("steer"), &["image-id".into()], "desktop"));
    assert!(!steer_while_busy(&bot("steer"), &[], "bot:scout"));
    assert!(!steer_while_busy(&bot("steer"), &[], "channel:launch"));
}

#[test]
fn a_failed_turn_restores_only_the_brief_it_composed() {
    let root = std::env::temp_dir().join(format!("pandacode-unbrief-{}", crate::storage::id()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let input = super::super::BotInput { name: "Scout".into(), role: "Research".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
    let bot = super::super::create(&store, &input, &root).unwrap();
    let (session, _) = super::super::thread_session(&store, &bot, super::super::DESKTOP, super::super::DESKTOP, "Scout · You").unwrap();

    super::super::mark_briefed(&store, &session, 5).unwrap();
    restore_brief(&store, &session, 4, 5).unwrap();
    assert_eq!(super::super::brief_version_of(&store, &session).unwrap(), 4, "undelivered brief goes out again");

    // A newer brief landed while the turn was failing: it stays.
    super::super::mark_briefed(&store, &session, 6).unwrap();
    restore_brief(&store, &session, 4, 5).unwrap();
    assert_eq!(super::super::brief_version_of(&store, &session).unwrap(), 6);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_team_leading_thread_takes_turns_only_on_a_full_access_bot() {
    let root = std::env::temp_dir().join(format!("pandacode-bot-team-gate-{}", crate::storage::id()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let input = super::super::BotInput { name: "Scout".into(), role: "r".into(), instructions: "i".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
    let mut bot = super::super::create(&store, &input, &root).unwrap();
    let (session, _) = super::super::thread_session(&store, &bot, "telegram", "chat-1", "Scout · Ana").unwrap();
    assert!(allow_team_turn(&store, &bot, &session).is_ok(), "no team: unchanged");
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,'{}')", [&session]).unwrap();
    for mode in ["ask", "auto", "review", "plan"] {
        bot.mode = mode.into();
        assert_eq!(allow_team_turn(&store, &bot, &session), Err(TEAM_NEEDS_FULL_BOT.into()), "{mode}");
    }
    bot.mode = "full".into();
    assert!(allow_team_turn(&store, &bot, &session).is_ok());
    // Checked before a turn is started or queued, so nothing runs for a refused message.
    let source = include_str!("gateway.rs");
    let start = &source[source.find("async fn start_or_queue(").unwrap()..];
    let gate = start.find("allow_team_turn(").unwrap();
    assert!(gate < start.find("message_queue::add(").unwrap() && gate < start.find("architect_start_in_project(").unwrap());
    // A chat reply approving a pending request is gated too; a denial is not.
    bot.mode = "ask".into();
    assert_eq!(allow_approval(&store, &bot, &session, true), Err(TEAM_NEEDS_FULL_BOT.into()));
    assert!(allow_approval(&store, &bot, &session, false).is_ok());
    let claiming = &source[source.find("pub(crate) fn claim_answer(").unwrap()..];
    assert!(claiming[..claiming.find("\n}\n").unwrap()].contains("allow_approval("));
    let answering = &source[source.find("async fn answer_approval(").unwrap()..];
    assert!(answering.find("claim_answer(").unwrap() < answering.find("answer(app").unwrap());
    // A queued message the gate holds is not sent; its sender is told once, at the turn end.
    bot.mode = "ask".into();
    assert!(next_queued(&store, &bot, &session).unwrap().is_none(), "nothing queued: nothing to tell");
    let queued = message_queue::add(&store, &session, "next step", &json!([])).unwrap();
    assert_eq!(next_queued(&store, &bot, &session).unwrap_err(), TEAM_NEEDS_FULL_BOT);
    bot.mode = "full".into();
    assert_eq!(next_queued(&store, &bot, &session).unwrap().unwrap().id, queued.id);
    let finished = &source[source.find("pub(crate) async fn run_finished(").unwrap()..];
    assert!(finished.contains("is_err_and(|error| error == TEAM_NEEDS_FULL_BOT)"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn allow_rules_never_grant_a_lasting_permission() {
    use guard::Decision::{Allow, Ask, Deny};
    assert!(matches!(rule_decision(Allow, false, false, "req-1"), Allow));
    assert!(matches!(rule_decision(Allow, true, false, "req-1"), Ask));
    assert!(matches!(rule_decision(Deny, true, false, "req-1"), Deny));
    assert!(matches!(rule_decision(Ask, true, false, "req-1"), Ask));
}

#[test]
fn queued_image_ids_are_saved_as_attachments_and_recovered() {
    let ids = vec!["image-a".into(), "image-b".into()];
    let attachments = image_attachments(&ids);
    assert_eq!(queued_prompt(&attachments).1, ids);
}

#[test]
fn only_admitted_or_failed_scheduled_runs_keep_their_entry() {
    assert!(!super::drops_scheduled_entry(&Ok(())), "started, steered or queued");
    assert!(!super::drops_scheduled_entry(&Err("The thread was deleted.".into())), "a real failure keeps its entry");
    assert!(super::drops_scheduled_entry(&Err(crate::CONSOLE_RUNNING_ERROR.into())), "a console opened after the precheck defers quietly");
    assert!(super::drops_scheduled_entry(&Err(crate::SHUTDOWN_ERROR.into())));
    let source = include_str!("gateway.rs");
    let run = &source[source.find("pub(crate) async fn run_scheduled(").unwrap()..];
    let run = &run[..run.find("\n}\n").unwrap()];
    assert_eq!(run.matches("\"scheduled\"").count(), 1, "one entry per run");
    let entry = run.find("\"scheduled\"").unwrap();
    let launch = run.find("start_or_queue(").unwrap();
    assert!(entry < launch, "recorded before the run's own entries");
    assert!(launch < run.find("super::unlog(").unwrap(), "a deferral takes it back");
}

#[test]
fn a_deferred_entry_is_taken_back_without_reordering_the_audit_trail() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::temp_dir().join(format!("pandacode-sched-audit-{}", crate::storage::id()));
    let input = super::super::BotInput { name: "Scout".into(), role: "Assistant".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
    let bot = super::super::create(&store, &input, &root).unwrap();
    let entry = super::super::log_entry(&store, &bot.id, "scheduled", "Scheduled: Retry", json!({})).unwrap();
    super::super::log(&store, &bot.id, "approval", "Asked: read a file", json!({})).unwrap();
    let deferred = super::super::log_entry(&store, &bot.id, "scheduled", "Scheduled: Later", json!({})).unwrap();
    super::super::unlog(&store, &bot.id, deferred).unwrap();
    let kinds: Vec<_> = super::super::activity(&store, &bot.id, None, 10).unwrap().into_iter().map(|a| (a.kind, a.summary)).collect();
    assert_eq!(kinds[0], ("approval".to_owned(), "Asked: read a file".to_owned()), "the run's entry follows its schedule entry");
    assert_eq!(kinds[1], ("scheduled".to_owned(), "Scheduled: Retry".to_owned()));
    assert!(!kinds.iter().any(|(_, summary)| summary == "Scheduled: Later"), "the deferred entry is gone");
    assert!(super::super::activity(&store, &bot.id, None, 10).unwrap().iter().any(|a| a.id == entry));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_console_owned_schedule_thread_is_refused_before_its_brief() {
    assert_eq!(console_refusal(false, true), Err(crate::CONSOLE_RUNNING_ERROR.into()), "deferred by the scheduler");
    assert!(console_refusal(true, true).is_ok(), "a running agent queues the turn instead");
    assert!(console_refusal(false, false).is_ok());
    let source = include_str!("gateway.rs");
    let run = &source[source.find("pub(crate) async fn run_scheduled(").unwrap()..];
    let run = &run[..run.find("\n}\n").unwrap()];
    let gate = run.find("refuse_console_owned(&state").unwrap();
    assert!(gate < run.find("\"scheduled\"").unwrap() && gate < run.find("compose(").unwrap());
    assert!(run[..gate].rfind("let store").unwrap() < run[..gate].rfind("};").unwrap(), "checked with the store unlocked");
    assert!(gate < run.find("start_or_queue(").unwrap(), "launch still refuses a console that opens later");
}

#[tokio::test]
async fn start_or_queue_does_not_steer_during_shutdown() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let session_id = {
        let store = state.store.lock().unwrap();
        store.create_session(&project, "codex", "default", "ask").unwrap().id
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    crate::run_requests::lock_agents(&state.agents)
        .unwrap()
        .insert(session_id.clone(), crate::RunningAgent::new(tx, Default::default()));
    let steer_bot = bot("steer");

    // 1. During shutdown, a scheduled run must neither steer nor enqueue: it defers with SHUTDOWN_ERROR
    //    so `run_scheduled` unlogs its entry and `run_tick` restores the schedule claim.
    state.shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
    let mut steered = 0usize;
    let mut queue_emits = 0usize;
    let mut launched = 0usize;
    let err = start_or_queue_with(
        &state,
        TurnRequest {
            bot: &steer_bot,
            session_id: &session_id,
            text: "Scheduled check".into(),
            image_ids: None,
            sender_id: "schedule",
            force_queue: false,
            scheduled: true,
        },
        |_| {
            steered += 1;
            std::future::ready(true)
        },
        || queue_emits += 1,
        |_, _| {
            launched += 1;
            std::future::ready(Ok(()))
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err, crate::SHUTDOWN_ERROR);
    assert_eq!((steered, queue_emits, launched), (0, 0, 0), "scheduled turn must not steer, queue or launch during shutdown");
    assert!(
        message_queue::list(&state.store.lock().unwrap(), Some(&session_id)).unwrap().is_empty(),
        "scheduled turn deferred by shutdown must not be added to the queue"
    );

    // 2. During shutdown, a non-scheduled busy message must not steer into the stopping agent:
    //    it falls back to the durable message queue instead.
    let res = start_or_queue_with(
        &state,
        TurnRequest {
            bot: &steer_bot,
            session_id: &session_id,
            text: "Please follow up".into(),
            image_ids: None,
            sender_id: "desktop",
            force_queue: false,
            scheduled: false,
        },
        |_| {
            steered += 1;
            std::future::ready(true)
        },
        || queue_emits += 1,
        |_, _| {
            launched += 1;
            std::future::ready(Ok(()))
        },
    )
    .await;
    assert!(res.is_ok());
    assert_eq!((steered, queue_emits, launched), (0, 1, 0), "inbound busy turn must durably queue instead of steering during shutdown");
    let queued = message_queue::list(&state.store.lock().unwrap(), Some(&session_id)).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].text, "Please follow up");

    // 3. If shutdown starts while a scheduled steer attempt fails, it still defers instead of queueing.
    state.shutdown.store(0, std::sync::atomic::Ordering::SeqCst);
    let state_ref = &state;
    let err = start_or_queue_with(
        &state,
        TurnRequest {
            bot: &steer_bot,
            session_id: &session_id,
            text: "Scheduled retry".into(),
            image_ids: None,
            sender_id: "schedule",
            force_queue: false,
            scheduled: true,
        },
        |_| {
            steered += 1;
            async move {
                state_ref.shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
                false
            }
        },
        || queue_emits += 1,
        |_, _| {
            launched += 1;
            std::future::ready(Ok(()))
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err, crate::SHUTDOWN_ERROR);
    assert_eq!((steered, queue_emits, launched), (1, 1, 0));
    assert_eq!(message_queue::list(&state.store.lock().unwrap(), Some(&session_id)).unwrap().len(), 1);

    // 4. Outside shutdown, busy steering works as before.
    state.shutdown.store(0, std::sync::atomic::Ordering::SeqCst);
    let res = start_or_queue_with(
        &state,
        TurnRequest {
            bot: &steer_bot,
            session_id: &session_id,
            text: "Live steer".into(),
            image_ids: None,
            sender_id: "desktop",
            force_queue: false,
            scheduled: false,
        },
        |_| {
            steered += 1;
            std::future::ready(true)
        },
        || queue_emits += 1,
        |_, _| {
            launched += 1;
            std::future::ready(Ok(()))
        },
    )
    .await;
    assert!(res.is_ok());
    assert_eq!((steered, queue_emits, launched), (2, 1, 0), "normal busy turn still steers when not shutting down");
}

/// A phone's message queued behind a bot's run frees a queue held for given-back messages only
/// after the queueing: a run that ended in between found the queue held and sent nothing.
#[test]
fn a_queue_freed_after_the_run_ended_is_sent_by_the_gateway() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let root = std::env::temp_dir().join(format!("pandacode-bot-released-{}", crate::storage::id()));
    let (bot, session, plain) = {
        let store = state.store.lock().unwrap();
        let input = super::super::BotInput { name: "Scout".into(), role: "Assistant".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
        let bot = super::super::create(&store, &input, &root).unwrap();
        let session = super::super::thread_session(&store, &bot, super::super::DESKTOP, super::super::DESKTOP, "Scout · You").unwrap().0;
        let returned = message_queue::add(&store, &session, "given back", &json!([])).unwrap();
        message_queue::mark_returned(&store, &returned.id).unwrap();
        crate::storage::backup::hold_restored(&store);
        (bot, session, store.create_session(&project, "codex", "default", "ask").unwrap().id)
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(session.clone(), crate::RunningAgent::new(tx, Default::default()));
    message_queue::add(&state.store.lock().unwrap(), &session, "from the phone", &json!([])).unwrap();
    assert!(left_behind(&state, &session).is_none(), "a working thread sends at its run's end");
    // The run ends before the message frees the queue: its end sends nothing.
    state.agents.lock().unwrap().remove(&session);
    assert_eq!(next_queued(&state.store.lock().unwrap(), &bot, &session), Ok(None));
    message_queue::set_queue_hold_state(&session, false, None);
    let (owner, thread) = left_behind(&state, &session).expect("so the release does");
    assert_eq!((owner.id.as_str(), thread.session_id.as_str()), (bot.id.as_str(), session.as_str()));
    assert_eq!(next_queued(&state.store.lock().unwrap(), &owner, &session).unwrap().unwrap().text, "given back");
    assert!(left_behind(&state, &plain).is_none(), "an ordinary task's queue is not the gateway's");
    // As at a run's end, a stopped or failed run keeps its queue. So does a paused bot.
    for status in ["interrupted", "error"] {
        state.store.lock().unwrap().db.execute("UPDATE sessions SET status=?2 WHERE id=?1", [&session, status]).unwrap();
        assert!(left_behind(&state, &session).is_none(), "{status}");
    }
    state.store.lock().unwrap().db.execute("UPDATE sessions SET status='idle' WHERE id=?1", [&session]).unwrap();
    super::super::set_paused(&state.store.lock().unwrap(), &bot.id, true).unwrap();
    assert!(left_behind(&state, &session).is_none());
    // Only a message frees it: a command or an approval says that it was none.
    let source = include_str!("gateway.rs");
    let deliver = &source[source.find("pub(crate) async fn deliver_with_queue(").unwrap()..];
    let deliver = &deliver[..deliver.find("\n}\n").unwrap()];
    let message = deliver.find("Command::Message => {}").unwrap();
    assert_eq!((deliver[..message].matches("Ok((session_id, false))").count(), deliver.matches("Ok((session_id, ").count()), (4, 5));
    assert!(deliver[message..].contains("Ok((session_id, true))"));
    let _ = std::fs::remove_dir_all(&root);
}

/// A run's end and a freed queue wake one thread at the same moment.
#[tokio::test]
async fn one_drain_sends_a_threads_queue_in_order_and_remembers_the_other_wake() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let task = state.store.lock().unwrap().create_session(&project, "codex", "default", "ask").unwrap().id;
    let ids = ["one", "two", "three"].map(|text| message_queue::add(&state.store.lock().unwrap(), &task, text, &json!([])).unwrap().id);
    let started = std::cell::RefCell::new(Vec::new());
    let launching = std::cell::Cell::new(0);
    let gate = tokio::sync::Semaphore::new(0);
    // Takes the first entry and is then held up in its launch, as `send_next`.
    let send = |again: bool| {
        let (state, task, started, launching, gate) = (&state, &task, &started, &launching, &gate);
        async move {
            let entry = {
                let store = state.store.lock().unwrap();
                let first = message_queue::list(&store, Some(task)).unwrap().remove(0);
                message_queue::take(&store, &first.id).unwrap()
            };
            launching.set(launching.get() + 1);
            assert_eq!(launching.get(), 1, "two launches at once");
            gate.acquire().await.unwrap().forget();
            started.borrow_mut().push((entry.id, again));
            launching.set(launching.get() - 1);
        }
    };
    let mut run_end = std::pin::pin!(drain_thread(&task, send));
    let first = std::future::poll_fn(|cx| std::task::Poll::Ready(std::future::Future::poll(run_end.as_mut(), cx).is_pending())).await;
    assert!(first, "in its launch");
    // Two more wakes meanwhile: neither takes an entry, and together they are one more look.
    drain_thread(&task, send).await;
    drain_thread(&task, send).await;
    assert_eq!(message_queue::list(&state.store.lock().unwrap(), Some(&task)).unwrap().len(), 2);
    gate.add_permits(2);
    run_end.await;
    assert_eq!(*started.borrow(), [(ids[0].clone(), false), (ids[1].clone(), true)]);
    // The next wake drains again, and the headless drain of the same id is another one.
    let _headless = crate::headless::try_begin_drain(&task).unwrap();
    gate.add_permits(1);
    drain_thread(&task, send).await;
    assert_eq!(started.borrow().len(), 3);
    // Looking again means the thread's state now, and a thread at work is left alone.
    let source = include_str!("gateway.rs");
    let body = |name: &str| { let at = &source[source.find(name).unwrap()..]; at[..at.find("\n}\n").unwrap()].to_owned() };
    assert!(body("pub(crate) async fn run_finished(").contains("if again { left_behind("));
    assert!(body("pub(crate) fn queue_released(").contains("drain_thread(&session_id, |_| send_found(&app, left_behind("));
    let next = body("async fn send_next(");
    assert!(next.find("busy_task(").unwrap() < next.find("message_queue::take(").unwrap());
    assert_eq!(source.matches("send_next(").count(), 2, "only a drain sends");
}

const CHANNEL_WORK: &str = "Work requested in #launch:\n\nship it";
const BOT_WORK: &str = "Message from Scout:\n\ndo it";
const PRIVATE: &str = "just between us";
const RESUME: &str = "Continue where you left off.";
const MOVED: &str = "Continue where you left off. (Moved to the connection “Work” because the default Claude Code setup reached its usage limit.)";

/// Writer's desktop thread with a channel delivery `d` and Scout's message `m` waiting for it.
fn collaboration() -> (Store, String, std::path::PathBuf) {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let root = std::env::temp_dir().join(format!("pandacode-bot-ended-{}", crate::storage::id()));
    let [scout, writer] = ["Scout", "Writer"].map(|name| {
        let input = super::super::BotInput { name: name.into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
        super::super::create(&store, &input, &root).unwrap()
    });
    let [from, session] = [&scout, &writer].map(|bot| super::super::thread_session(&store, bot, super::super::DESKTOP, super::super::DESKTOP, "You").unwrap().0);
    let channel = shared_channels::create(&store, "launch", std::slice::from_ref(&writer.id)).unwrap();
    store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('post',?1,'user','ship it','queued',1)", [&channel.id]).unwrap();
    store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES('d',?1,'post',?2,?3,'queued',1,1)", [&channel.id, &writer.id, &session]).unwrap();
    store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) VALUES('m',?1,?2,?3,?4,'desktop','desktop','do it','queued',1,1,1)", [&scout.id, &writer.id, &from, &session]).unwrap();
    (store, session, root)
}

use shared_channels::{Launch, Running};

fn start(store: &Store, session: &str, prompt: &str, launch: Option<Launch>) -> i64 {
    let turn = store.start_turn_message(session, prompt).unwrap();
    shared_channels::bind_turn(store, session, turn, prompt, launch);
    turn
}

fn backup(store: &Store, session: &str) -> Option<Launch> {
    let previous = store.db.query_row("SELECT max(id) FROM messages WHERE session_id=?1 AND role='user'", [session], |row| row.get(0)).unwrap();
    Some(Launch::Backup(previous))
}

/// A run of `prompt` that ends as in `bots::run_finished`: the queue sends `next` before the run is
/// settled. A `held` run failed and moved to a backup model or a hold, which settles nothing yet.
/// Returns the updates sent to other bots.
fn run(store: &Store, session: &str, prompt: &str, launch: Option<Launch>, outcome: &str, reply: &str, next: Option<(&str, &str)>) -> Vec<String> {
    let turn = start(store, session, prompt, launch);
    let (request, superseded) = shared_channels::ended_request(store, session, turn, outcome != "held");
    if let Some((id, next)) = next { assert!(shared_channels::promote_entry(store, session, next, Some(id)).is_some()); }
    superseded.into_iter().map(|request| (request, "failed", ""))
        .chain(request.filter(|_| outcome != "held").map(|request| (request, outcome, reply)))
        .filter_map(|(request, outcome, reply)| shared_channels::settle(store, &request, outcome, reply).0)
        .map(|update| update.text).collect()
}

fn clean_end(store: &Store, session: &str, prompt: &str, launch: Option<Launch>, reply: &str, next: Option<(&str, &str)>) -> Vec<String> {
    run(store, session, prompt, launch, "completed", reply, next)
}

fn text_of(store: &Store, sql: &str) -> String {
    store.db.query_row(sql, [], |row| row.get(0)).unwrap()
}
const DELIVERY: &str = "SELECT status FROM bot_shared_channel_deliveries WHERE id='d'";
const MESSAGE: &str = "SELECT status FROM bot_messages WHERE id='m'";
const REPLIES: &str = "SELECT COALESCE(group_concat(text,'|'),'') FROM bot_shared_channel_messages WHERE kind='reply'";

#[test]
fn a_private_reply_is_never_published_as_the_next_channel_requests_answer() {
    let (store, session, root) = collaboration();
    assert!(clean_end(&store, &session, PRIVATE, None, "private words", Some(("d", CHANNEL_WORK))).is_empty());
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("in_progress".into(), String::new()));
    assert!(clean_end(&store, &session, CHANNEL_WORK, Some(Launch::Request(Running::Delivery("d".into()))), "shipped", None).is_empty());
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("completed".into(), "shipped".into()));
    assert!(clean_end(&store, &session, PRIVATE, None, "more private words", None).is_empty());
    assert_eq!(text_of(&store, REPLIES), "shipped", "published once");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_private_reply_is_never_sent_as_the_next_bot_messages_update() {
    let (store, session, root) = collaboration();
    assert!(clean_end(&store, &session, PRIVATE, None, "private words", Some(("m", BOT_WORK))).is_empty());
    assert_eq!(text_of(&store, MESSAGE), "in_progress");
    assert_eq!(clean_end(&store, &session, BOT_WORK, Some(Launch::Request(Running::Message("m".into()))), "did it", None), ["Update from Writer:\n\ndid it"]);
    assert_eq!(text_of(&store, MESSAGE), "completed");
    assert!(clean_end(&store, &session, PRIVATE, None, "more private words", None).is_empty());
    assert_eq!(text_of(&store, "SELECT result FROM bot_messages WHERE id='m'"), "did it");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn each_tracked_request_gets_its_own_runs_reply() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
    assert_eq!(clean_end(&store, &session, BOT_WORK, Some(Launch::Request(request)), "did it", Some(("d", CHANNEL_WORK))), ["Update from Writer:\n\ndid it"]);
    assert_eq!((text_of(&store, MESSAGE), text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("completed".into(), "in_progress".into(), String::new()));
    assert!(clean_end(&store, &session, CHANNEL_WORK, Some(Launch::Request(Running::Delivery("d".into()))), "shipped", None).is_empty());
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("completed".into(), "shipped".into()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_failed_run_keeps_its_request_until_it_is_settled() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    // The run failed and moved to a backup model or a hold: nothing settles, the record stays.
    assert!(run(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "held", "", None).is_empty());
    assert_eq!(text_of(&store, DELIVERY), "in_progress");
    assert!(clean_end(&store, &session, CHANNEL_WORK, backup(&store, &session), "shipped by the backup", None).is_empty());
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("completed".into(), "shipped by the backup".into()));
    // A failure that settles marks its own request failed and publishes nothing.
    let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
    let updates = run(&store, &session, BOT_WORK, Some(Launch::Request(request)), "failed", "half an answer", None);
    assert!(updates[0].starts_with("Update from Writer:\n\nI couldn't finish"));
    assert_eq!((text_of(&store, MESSAGE), text_of(&store, REPLIES)), ("failed".into(), "shipped by the backup".into()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stopped_request_never_takes_the_next_runs_place() {
    let (store, session, root) = collaboration();
    // The channel's Stop already settled its request.
    shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    store.db.execute("UPDATE bot_shared_channel_deliveries SET status='stopped' WHERE id='d'", []).unwrap();
    let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
    assert_eq!(clean_end(&store, &session, BOT_WORK, Some(Launch::Request(request)), "did it", None), ["Update from Writer:\n\ndid it"]);
    assert!(clean_end(&store, &session, PRIVATE, None, "private words", None).is_empty());
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("stopped".into(), String::new()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_ended_runs_request_is_decided_before_the_gateway_can_start_the_next() {
    let source = include_str!("../bots.rs");
    let end = &source[source.find("pub(crate) fn run_finished(").unwrap()..];
    let end = &end[..end.find("\n}\n").unwrap()];
    let decided = end.find("ended_request(").unwrap();
    // The caller holds the run registry, so no turn can start before this returns.
    assert!(decided < end.find("spawn(").unwrap() && decided < end.find("gateway::run_finished(").unwrap());
}

#[test]
fn a_run_stopped_in_the_bots_thread_stops_its_request_and_no_private_reply_answers_it() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    assert!(run(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "stopped", "half shipped", None).is_empty());
    // Both stopped, so the channel offers Continue.
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, "SELECT status FROM bot_shared_channel_messages WHERE id='post'")), ("stopped".into(), "stopped".into()));
    let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
    assert!(run(&store, &session, BOT_WORK, Some(Launch::Request(request)), "stopped", "half done", None).is_empty(), "no update for a stopped request");
    assert_eq!(text_of(&store, MESSAGE), "stopped");
    assert!(clean_end(&store, &session, PRIVATE, None, "private words", None).is_empty());
    assert_eq!((text_of(&store, REPLIES), text_of(&store, "SELECT COALESCE(result,'') FROM bot_messages")), (String::new(), String::new()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stopped_private_run_leaves_waiting_requests_alone() {
    let (store, session, root) = collaboration();
    assert!(run(&store, &session, PRIVATE, None, "stopped", "private words", None).is_empty());
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, MESSAGE)), ("queued".into(), "queued".into()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_private_turn_during_a_hold_fails_the_held_request_and_publishes_nothing() {
    for outcome in ["completed", "held", "failed", "stopped"] {
        let (store, session, root) = collaboration();
        let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
        run(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "held", "", None);
        assert!(run(&store, &session, PRIVATE, None, outcome, "private words", None).is_empty());
        assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("failed".into(), String::new()), "{outcome}");
        // Nor does what continues the private turn, on a backup model or at the reset.
        clean_end(&store, &session, PRIVATE, None, "private words", None);
        clean_end(&store, &session, RESUME, shared_channels::launch_for(&store, &session, RESUME, false, true), "more private words", None);
        assert_eq!(text_of(&store, REPLIES), "", "{outcome}");
        // The bot that asked hears that it failed, never the private words.
        let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
        run(&store, &session, BOT_WORK, Some(Launch::Request(request)), "held", "", None);
        let updates = run(&store, &session, PRIVATE, None, outcome, "private words", None);
        assert!(updates.len() == 1 && updates[0].contains("I couldn't finish"), "{outcome}: {updates:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn copied_notice_with_private_text_ends_the_hold() {
    for private in [format!("{MOVED} My question?"), MOVED.replace("Work", "Work and my question?"),
                    MOVED.replace(" setup", " setup and my question?"), MOVED.to_lowercase()] {
        let (store, session, root) = collaboration();
        for (id, prompt, status) in [("d", CHANNEL_WORK, DELIVERY), ("m", BOT_WORK, MESSAGE)] {
            let request = shared_channels::promote_entry(&store, &session, prompt, Some(id)).unwrap();
            run(&store, &session, prompt, Some(Launch::Request(request)), "held", "", None);
            let updates = clean_end(&store, &session, &private, shared_channels::launch_for(&store, &session, &private, false, true), "secret", None);
            assert_eq!(text_of(&store, status), "failed", "{private}");
            assert_eq!(text_of(&store, REPLIES), "");
            assert!(updates.iter().all(|text| !text.contains("secret")));
        }
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn reply_stops_at_a_copied_notice_with_a_private_question() {
    let (store, session, root) = collaboration();
    let turn = store.start_turn_message(&session, CHANNEL_WORK).unwrap();
    store.message(&session, "assistant", "public").unwrap();
    store.message(&session, "user", &format!("{MOVED} My question?")).unwrap();
    store.message(&session, "assistant", "secret").unwrap();
    assert_eq!(shared_channels::latest_reply(&store, &session, turn).unwrap(), "public");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn channel_stop_follows_resumes_only_until_a_private_prompt() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    run(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "held", "", None);
    let matches = || shared_channels::matches_delivery(&store, &session, "d").unwrap();
    for prompt in [RESUME, MOVED] {
        start(&store, &session, prompt, shared_channels::launch_for(&store, &session, prompt, false, true));
        assert!(matches(), "{prompt}");
    }
    store.message(&session, "user", &format!("{MOVED} My question?")).unwrap();
    assert!(!matches());
    store.message(&session, "user", RESUME).unwrap();
    assert!(!matches());
    clean_end(&store, &session, PRIVATE, None, "secret", None);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_held_request_is_answered_by_its_backup_run_or_its_resume_at_the_reset() {
    let named = MOVED.replace("the default Claude Code setup", "“Home” because %_");
    let target = MOVED.replace("Work", "“Home” because %_");
    for prompt in [CHANNEL_WORK, RESUME, MOVED, &named, &target] {
        let (store, session, root) = collaboration();
        let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
        run(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "held", "", None);
        // A goal control has no prompt of its own: the hold stands.
        assert_eq!(shared_channels::ended_request(&store, &session, 0, true), (None, Vec::new()));
        // The first continuation hits a limit too.
        let continuing = || if prompt == CHANNEL_WORK { backup(&store, &session) } else { shared_channels::launch_for(&store, &session, prompt, false, true) };
        run(&store, &session, prompt, continuing(), "held", "", None);
        clean_end(&store, &session, prompt, continuing(), "shipped", None);
        assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("completed".into(), "shipped".into()), "{prompt}");
        let _ = std::fs::remove_dir_all(&root);
    }
    // The words the window and `serve` send at the reset.
    let sends = format!("text = '{RESUME}'");
    assert!(include_str!("../../../src/main.ts").contains(&sends) && include_str!("../headless.rs").contains(RESUME));
    let template = MOVED.replace("Work", "${target.name}").replace("the default Claude Code setup", "${from}");
    assert!(include_str!("../../../src/main.ts").contains(&format!("`{template}`")));
}

#[test]
fn another_request_during_a_hold_gets_its_own_reply_and_fails_the_held_one() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
    run(&store, &session, BOT_WORK, Some(Launch::Request(request)), "held", "", None);
    let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    let updates = clean_end(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "shipped", None);
    assert!(updates.len() == 1 && updates[0].contains("I couldn't finish"), "{updates:?}");
    assert_eq!((text_of(&store, MESSAGE), text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("failed".into(), "completed".into(), "shipped".into()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn untracked_requests_are_never_credited_after_a_restart() {
    let (store, session, root) = collaboration();
    // In progress in the database, unknown to this process.
    store.db.execute_batch("UPDATE bot_shared_channel_deliveries SET status='in_progress'; UPDATE bot_messages SET status='in_progress'").unwrap();
    assert!(clean_end(&store, &session, PRIVATE, None, "private words", None).is_empty());
    assert_eq!((text_of(&store, MESSAGE), text_of(&store, REPLIES)), ("in_progress".into(), String::new()));
    clean_end(&store, &session, CHANNEL_WORK, None, "shipped", None);
    assert_eq!((text_of(&store, DELIVERY), text_of(&store, REPLIES)), ("in_progress".into(), String::new()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stopped_run_reaches_only_its_requests_settlement() {
    let lib = include_str!("../lib.rs");
    let call = lib.find("bots::run_finished(&app, &session_id, turn_message_id, successful, was_stopped);").unwrap();
    assert!(lib[call..].lines().nth(1).unwrap().trim() == "if !was_stopped {" && lib[call..].lines().nth(2).unwrap().contains("schedules::run_finished("));
    let source = include_str!("../bots.rs");
    let end = &source[source.find("pub(crate) fn run_finished(").unwrap()..];
    // `gateway::run_finished` does the backup switch, the reply and the queue.
    assert!(end[..end.find("\n}\n").unwrap()].contains("if stopped || gateway::run_finished("));
}

#[test]
fn attribution_promotes_only_the_launched_sender_in_either_order() {
    let long = "status?\n\nFor the payroll project";
    let short = "status?";
    for (scout, analyst, launched) in [
        (long, short, "m"),
        (long, short, "n"),
        (short, long, "n"),
        (short, short, "n"),
    ] {
        let (sender, body, waiting) = if launched == "m" { ("Scout", scout, "n") } else { ("Analyst", analyst, "m") };
        let prompt = format!("Message from {sender}:\n\n{body}");
        let (store, session, root) = collaboration();
        let input = super::super::BotInput { name: "Analyst".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
        let other = super::super::create(&store, &input, &root).unwrap();
        store.db.execute("UPDATE bot_messages SET text=?1 WHERE id='m'", [scout]).unwrap();
        store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',?1,target_bot_id,source_session_id,target_session_id,'desktop','desktop',?2,'queued',1,2,2 FROM bot_messages WHERE id='m'", [other.id.as_str(), analyst]).unwrap();
        let expected = shared_channels::Running::Message(launched.into());
        assert_eq!(shared_channels::promote_entry(&store, &session, &prompt, Some(launched)), Some(expected.clone()));
        let turn = start(&store, &session, &prompt, Some(Launch::Request(expected.clone())));
        let status = |id: &str| store.db.query_row("SELECT status FROM bot_messages WHERE id=?1", [id], |r| r.get::<_,String>(0)).unwrap();
        assert_eq!(status(waiting), "queued");
        assert_eq!(shared_channels::ended_request(&store, &session, turn, true), (Some(expected.clone()), vec![]));
        shared_channels::settle(&store, &expected, "completed", "answer");
        assert_eq!(status(launched), "completed");
        assert_eq!(status(waiting), "queued");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn attribution_ends_at_the_first_private_steer() {
    for public in ["public", ""] {
        let (store, session, root) = collaboration();
        let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
        let turn = start(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)));
        if !public.is_empty() { store.message(&session, "assistant", public).unwrap(); }
        store.message(&session, "user", PRIVATE).unwrap();
        store.message(&session, "assistant", "private answer").unwrap();
        let reply = shared_channels::latest_reply(&store, &session, turn).unwrap();
        let request = shared_channels::ended_request(&store, &session, turn, true).0.unwrap();
        shared_channels::settle(&store, &request, "completed", &reply);
        assert_eq!(text_of(&store, REPLIES), public);
        assert_eq!(text_of(&store, DELIVERY), "completed");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn attribution_uses_the_queue_id_for_identical_requests_and_promotes_once() {
    let (store, session, root) = collaboration();
    store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',source_bot_id,target_bot_id,source_session_id,target_session_id,'desktop','desktop',text,'queued',1,2,2 FROM bot_messages WHERE id='m'", []).unwrap();
    let launched = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("n")).unwrap();
    assert_eq!(launched, shared_channels::Running::Message("n".into()));
    assert_eq!(shared_channels::promote_entry(&store, &session, BOT_WORK, None), None);
    let turn = start(&store, &session, BOT_WORK, Some(Launch::Request(launched.clone())));
    assert_eq!(text_of(&store, MESSAGE), "queued");
    assert_eq!(shared_channels::ended_request(&store, &session, turn, true), (Some(launched), vec![]));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn attribution_uses_the_id_when_another_body_looks_like_context() {
    let (store, session, root) = collaboration();
    assert_eq!(shared_channels::promote_entry(&store, &session, &format!("{BOT_WORK}\n\nFor the payroll project"), None), None);
    let prompt = format!("{BOT_WORK}\n\nFile: report");
    store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',source_bot_id,target_bot_id,source_session_id,target_session_id,'desktop','desktop',?1,'queued',1,2,2 FROM bot_messages WHERE id='m'", ["do it\n\nFile: report"]).unwrap();
    let request = shared_channels::promote_entry(&store, &session, &prompt, Some("n")).unwrap();
    assert_eq!(request, shared_channels::Running::Message("n".into()));
    let turn = start(&store, &session, &prompt, Some(Launch::Request(request.clone())));
    store.message(&session, "user", RESUME).unwrap();
    store.message(&session, "assistant", "first").unwrap();
    store.message(&session, "user", MOVED).unwrap();
    store.message(&session, "assistant", "second").unwrap();
    store.message(&session, "user", PRIVATE).unwrap();
    store.message(&session, "assistant", "secret").unwrap();
    assert_eq!(shared_channels::latest_reply(&store, &session, turn).unwrap(), "first\n\nsecond");
    assert_eq!(shared_channels::ended_request(&store, &session, turn, true), (Some(request), vec![]));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(start_paused = true)]
async fn late_steers_keep_private_answers_out_of_both_destinations() {
    for (id, prompt, destination) in [("d", CHANNEL_WORK, REPLIES), ("m", BOT_WORK, "SELECT result FROM bot_messages WHERE id='m'")] {
        for steer in [PRIVATE, RESUME, MOVED, "unsaved", "refused"] {
            let (store, session, root) = collaboration();
            let request = shared_channels::promote_entry(&store, &session, prompt, Some(id)).unwrap();
            let turn = start(&store, &session, prompt, Some(Launch::Request(request)));
            store.message(&session, "assistant", "public").unwrap();
            let id = crate::storage::id();
            let (tx, rx) = tokio::sync::oneshot::channel();
            message_queue::steer_boundary(&store, &session, &id);
            let wait = message_queue::await_steer(&id, rx, std::time::Duration::from_secs(15));
            match steer {
                PRIVATE => {
                    assert!(wait.await.unwrap_err().contains("in time"));
                    assert!(tx.send(Ok(json!({}))).is_err());
                }
                "refused" => {
                    tx.send(Err("busy".into())).unwrap();
                    assert_eq!(wait.await.unwrap_err(), "busy");
                }
                _ => {
                    tx.send(Ok(json!({}))).unwrap();
                    wait.await.unwrap();
                    if steer != "unsaved" { store.message(&session, "user", steer).unwrap(); }
                }
            }
            store.message(&session, "assistant", "answer").unwrap();
            if steer == PRIVATE {
                message_queue::steer_boundary(&store, &session, &crate::storage::id());
            }
            let request = shared_channels::ended_request(&store, &session, turn, true).0.unwrap();
            let reply = shared_channels::latest_reply(&store, &session, turn).unwrap();
            message_queue::clear_steer_boundaries(&session);
            shared_channels::settle(&store, &request, "completed", &reply);
            let next = store.start_turn_message(&session, "next").unwrap();
            store.message(&session, "assistant", "next answer").unwrap();
            assert_eq!(shared_channels::latest_reply(&store, &session, next).unwrap(), "next answer");
            let result = text_of(&store, destination);
            let _ = std::fs::remove_dir_all(root);
            assert_eq!(result, if steer == "refused" { "public\n\nanswer" } else { "public" }, "{prompt}, {steer}");
        }
    }
}

#[test]
fn queued_requests_survive_sender_and_channel_renames() {
    let (store, session, root) = collaboration();
    for (id, prompt) in [("d", CHANNEL_WORK), ("m", BOT_WORK)] {
        message_queue::add_as(&store, Some(id), &session, prompt, &json!([])).unwrap();
    }
    store.db.execute_batch("UPDATE bots SET name='Renamed' WHERE name='Scout'; UPDATE bot_shared_channels SET name='renamed'").unwrap();
    for (id, prompt, destination) in [("d", CHANNEL_WORK, REPLIES), ("m", BOT_WORK, "SELECT result FROM bot_messages WHERE id='m'")] {
        let entry = message_queue::take(&store, id).unwrap();
        let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id)).unwrap();
        let updates = clean_end(&store, &session, prompt, Some(Launch::Request(request)), "done", None);
        assert_eq!(updates.len(), usize::from(id == "m"));
        assert_eq!(text_of(&store, destination), "done");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_queue_renamed_sender_receives_one_reply() {
    let (store, session, root) = collaboration();
    let asker = text_of(&store, "SELECT source_bot_id FROM bot_messages WHERE id='m'");
    message_queue::add_as(&store, Some("old"), &session, BOT_WORK, &json!([])).unwrap();
    store.db.execute("UPDATE bots SET name='Renamed' WHERE name='Scout'", []).unwrap();
    super::super::startup_prepare(&store).unwrap();
    let entry = message_queue::take(&store, "m").unwrap();
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id)).unwrap();
    let turn = start(&store, &session, &entry.text, Some(Launch::Request(request)));
    let (request, others) = shared_channels::ended_request(&store, &session, turn, true);
    assert!(others.is_empty());
    let request = request.unwrap();
    let update = shared_channels::settle(&store, &request, "completed", "done").0.unwrap();
    assert_eq!(update.bot_id, asker);
    assert_eq!(update.text, "Update from Writer:\n\ndone");
    assert!(shared_channels::settle(&store, &request, "completed", "again").0.is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_queue_renamed_channel_receives_one_reply() {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some("old"), &session, WITH_HISTORY, &json!([])).unwrap();
    store.db.execute("UPDATE bot_shared_channels SET name='renamed'", []).unwrap();
    super::super::startup_prepare(&store).unwrap();
    let entry = message_queue::take(&store, "d").unwrap();
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id)).unwrap();
    assert!(clean_end(&store, &session, &entry.text, Some(Launch::Request(request)), "done", None).is_empty());
    assert_eq!(text_of(&store, REPLIES), "done");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_queue_reserves_exact_senders_before_matching_old_names() {
    for both_renamed in [false, true] {
        let (store, session, root) = collaboration();
        let input = super::super::BotInput { name: "Reader".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() };
        let reader = super::super::create(&store, &input, &root).unwrap();
        let from = super::super::thread_session(&store, &reader, "desktop", "desktop", "You").unwrap().0;
        store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',?1,target_bot_id,?2,target_session_id,'desktop','desktop',text,'queued',1,2,2 FROM bot_messages WHERE id='m'", [&reader.id,&from]).unwrap();
        message_queue::add_as(&store, Some("old1"), &session, &BOT_WORK.replace("Scout", "Reader"), &json!([])).unwrap();
        message_queue::add_as(&store, Some("old2"), &session, BOT_WORK, &json!([])).unwrap();
        store.db.execute("UPDATE bots SET name='New '||name WHERE name='Reader' OR (?1 AND name='Scout')", [both_renamed]).unwrap();
        super::super::startup_prepare(&store).unwrap();
        let queue = message_queue::list(&store, Some(&session)).unwrap();
        assert_eq!((&*queue[0].id, &*queue[1].id), if both_renamed { ("old1", "old2") } else { ("n", "m") });
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn legacy_queue_ambiguous_context_also_blocks_the_shorter_entry() {
    let (store, session, root) = collaboration();
    store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',source_bot_id,target_bot_id,source_session_id,target_session_id,'desktop','desktop',?1,'queued',1,2,2 FROM bot_messages WHERE id='m'", ["do it\n\nFile: report"]).unwrap();
    message_queue::add_as(&store, Some("short"), &session, BOT_WORK, &json!([])).unwrap();
    message_queue::add_as(&store, Some("long"), &session, &format!("{BOT_WORK}\n\nFile: report"), &json!([])).unwrap();
    store.db.execute("UPDATE bots SET name='Renamed' WHERE name='Scout'", []).unwrap();
    super::super::startup_prepare(&store).unwrap();
    let queue = message_queue::list(&store, Some(&session)).unwrap();
    assert_eq!((&*queue[0].id, &*queue[1].id), ("short", "long"));
    let _ = std::fs::remove_dir_all(root);
}

fn saved_request(
    id: &str,
    prompt: &str,
    edited: &str,
    restore: bool,
    attachments: serde_json::Value,
) {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some(id), &session, prompt, &json!([])).unwrap();
    if restore {
        let mut entry = message_queue::take(&store, id).unwrap();
        entry.text = edited.into();
        entry.attachments = attachments.clone();
        message_queue::restore(&store, &entry).unwrap();
    } else {
        let origin = crate::turn_origin::Origin::Attended;
        message_queue::update(&store, id, edited, &attachments, origin).unwrap();
    }
    let changed = prompt != edited || attachments != json!([]);
    let status = if changed { "failed" } else { "queued" };
    let before = text_of(&store, if id == "d" { DELIVERY } else { MESSAGE });
    let post = text_of(
        &store,
        "SELECT status FROM bot_shared_channel_messages WHERE id='post'",
    );
    let entry = message_queue::take(&store, id).unwrap();
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id));
    let updates = clean_end(&store, &session, &entry.text, request.map(Launch::Request), "answer", None);
    let _ = std::fs::remove_dir_all(root);
    assert!(updates.is_empty());
    assert_eq!(
        text_of(&store, REPLIES),
        if changed { "" } else { "answer" }
    );
    assert_eq!(before, status);
    if id == "d" {
        assert_eq!(post, status);
    }
}

const WITH_HISTORY: &str =
    "Work requested in #launch:\n\nship it\n\nRecent messages in #launch (context, oldest first):\n- You: ready";

#[test]
fn queue_save_after_history_is_private() {
    let edited = format!("{WITH_HISTORY}\n{PRIVATE}");
    saved_request("d", WITH_HISTORY, &edited, false, json!([]));
}

#[test]
fn queue_save_changed_channel_header_is_private() {
    let edited = CHANNEL_WORK.replace("launch", "other");
    saved_request("d", CHANNEL_WORK, &edited, false, json!([]));
}

#[test]
fn queue_save_changed_direct_header_is_private() {
    let edited = BOT_WORK.replace("Scout", "Other");
    saved_request("m", BOT_WORK, &edited, false, json!([]));
}

#[test]
fn queue_save_identical_still_replies() {
    saved_request("d", WITH_HISTORY, WITH_HISTORY, false, json!([]));
    saved_request("d", WITH_HISTORY, WITH_HISTORY, true, json!([]));
}

#[test]
fn queue_save_changed_attachments_is_private() {
    saved_request("d", CHANNEL_WORK, CHANNEL_WORK, false, json!(["file"]));
}

#[test]
fn queue_save_restored_edits_are_private() {
    saved_request("d", CHANNEL_WORK, CHANNEL_WORK, true, json!(["file"]));
    let edited = format!("{WITH_HISTORY}\n{PRIVATE}");
    saved_request("d", WITH_HISTORY, &edited, true, json!([]));
}

fn rewritten_request(id: &str, prompt: &str, status: &str) {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some(id), &session, prompt, &json!([])).unwrap();
    message_queue::update(&store, id, PRIVATE, &json!([]), crate::turn_origin::Origin::Attended).unwrap();
    let entry = message_queue::take(&store, id).unwrap();
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id));
    let updates = clean_end(&store, &session, &entry.text, request.map(Launch::Request), "private answer", None);
    let _ = std::fs::remove_dir_all(root);
    assert!(updates.is_empty());
    assert_eq!(text_of(&store, REPLIES), "");
    assert_eq!(text_of(&store, status), "failed");
    if id == "d" {
        assert_eq!(text_of(&store, "SELECT status FROM bot_shared_channel_messages WHERE id='post'"), "failed");
    }
}

#[test]
fn rewritten_channel_request_is_private() {
    rewritten_request("d", CHANNEL_WORK, DELIVERY);
}

#[test]
fn rewritten_direct_request_is_private() {
    rewritten_request("m", BOT_WORK, MESSAGE);
}

#[test]
fn rewritten_requests_fail_on_restart_without_losing_the_edits() {
    let (store, session, root) = collaboration();
    for (id, prompt) in [("d", CHANNEL_WORK), ("m", BOT_WORK)] {
        message_queue::add_as(&store, Some(id), &session, prompt, &json!([])).unwrap();
        let edited = format!("{prompt}\n\nprivate instructions");
        message_queue::update(&store, id, &edited, &json!([]), crate::turn_origin::Origin::Attended).unwrap();
    }
    shared_channels::reconcile_in_progress(&store).unwrap();
    let _ = std::fs::remove_dir_all(root);
    assert_eq!([text_of(&store, DELIVERY), text_of(&store, MESSAGE)], ["failed", "failed"]);
    assert_eq!(message_queue::list(&store, Some(&session)).unwrap().len(), 2);
}

#[test]
fn rewritten_assignment_cannot_claim_another_waiting_request_by_text() {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some("d"), &session, CHANNEL_WORK, &json!([])).unwrap();
    message_queue::update(&store, "d", BOT_WORK, &json!([]), crate::turn_origin::Origin::Attended).unwrap();
    let entry = message_queue::take(&store, "d").unwrap();
    assert_eq!(shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id)), None);
    let turn = store.start_turn_message(&session, &entry.text).unwrap();
    let ended = shared_channels::ended_request(&store, &session, turn, true);
    let _ = std::fs::remove_dir_all(root);
    assert_eq!(ended, (None, vec![]));
    assert_eq!(text_of(&store, MESSAGE), "queued");
    assert_eq!(text_of(&store, DELIVERY), "failed");
}

fn legacy_queue_edit(prompt: &str, status: &str) {
    let (store, session, root) = collaboration();
    message_queue::add(&store, &session, prompt, &json!([])).unwrap();
    super::super::startup_prepare(&store).unwrap();
    let id = &message_queue::list(&store, Some(&session)).unwrap()[0].id;
    let edited = format!("{prompt}\n{PRIVATE}");
    message_queue::update(&store, id, &edited, &json!([]), crate::turn_origin::Origin::Attended).unwrap();
    let before = text_of(&store, status);
    let entry = message_queue::take(&store, id).unwrap();
    assert_eq!(entry.text, edited);
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(id));
    let updates = clean_end(&store, &session, &entry.text, request.map(Launch::Request), "private answer", None);
    let _ = std::fs::remove_dir_all(root);
    assert!(updates.is_empty());
    assert_eq!(text_of(&store, REPLIES), "");
    assert_eq!(before, "failed");
}

#[test]
fn legacy_queue_channel_edit_stays_private() {
    legacy_queue_edit(WITH_HISTORY, DELIVERY);
}

#[test]
fn legacy_queue_direct_edit_stays_private() {
    legacy_queue_edit("Message from Scout:\n\ndo it\n\nFile: report", MESSAGE);
}

#[test]
fn legacy_queue_identical_requests_pair_in_order() {
    let (store, session, root) = collaboration();
    store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',source_bot_id,target_bot_id,source_session_id,target_session_id,'desktop','desktop',text,'queued',1,2,2 FROM bot_messages WHERE id='m'", []).unwrap();
    for id in ["old2", "old1"] {
        message_queue::add_as(&store, Some(id), &session, BOT_WORK, &json!([])).unwrap();
    }
    super::super::startup_prepare(&store).unwrap();
    let queue = message_queue::list(&store, Some(&session)).unwrap();
    assert_eq!((&*queue[0].id, &*queue[1].id), ("m", "n"));
    message_queue::update(&store, "m", PRIVATE, &json!([]), crate::turn_origin::Origin::Attended).unwrap();
    assert_eq!(text_of(&store, MESSAGE), "failed");
    let entry = message_queue::take(&store, "n").unwrap();
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id)).unwrap();
    assert_eq!(clean_end(&store, &session, &entry.text, Some(Launch::Request(request)), "done", None).len(), 1);
    assert_eq!(text_of(&store, "SELECT result FROM bot_messages WHERE id='n'"), "done");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_queue_restored_assignment_survives_two_startups_and_replies() {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some("old"), &session, WITH_HISTORY, &json!([])).unwrap();
    store.db.execute_batch(crate::storage::backup::RESTORED_QUEUE).unwrap();
    store.db.execute("INSERT INTO restored_queue VALUES('old')", []).unwrap();
    for _ in 0..2 {
        super::super::startup_prepare(&store).unwrap();
        assert_eq!(text_of(&store, "SELECT id FROM restored_queue"), "d");
        assert_eq!(text_of(&store, DELIVERY), "queued");
    }
    assert!(message_queue::is_queue_held(&session));
    message_queue::set_queue_held(&session, false);
    let entry = message_queue::take(&store, "d").unwrap();
    let request = shared_channels::promote_entry(&store, &session, &entry.text, Some(&entry.id)).unwrap();
    clean_end(&store, &session, &entry.text, Some(Launch::Request(request)), "done", None);
    assert_eq!(text_of(&store, REPLIES), "done");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_queue_fallback_cannot_take_another_entrys_request() {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some("m"), &session, BOT_WORK, &json!([])).unwrap();
    assert!(shared_channels::promote_entry(&store, &session, BOT_WORK, Some("other")).is_none());
    assert_eq!(text_of(&store, MESSAGE), "queued");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_queue_link_is_atomic_and_skips_newer_schemas() {
    let (store, session, root) = collaboration();
    message_queue::add_as(&store, Some("old"), &session, BOT_WORK, &json!([])).unwrap();
    store.db.execute_batch(
        "INSERT INTO queue_deliveries SELECT id,session_id,'owner',text,attachments,created_at,updated_at,unattended FROM queued_messages;
         CREATE TRIGGER refuse_link BEFORE UPDATE OF id ON queue_deliveries
         BEGIN SELECT RAISE(ABORT,'refused'); END;"
    ).unwrap();
    for (setup, expected) in [("", "old"), ("DROP TRIGGER refuse_link; PRAGMA user_version=39", "old"), ("PRAGMA user_version=37", "m")] {
        store.db.execute_batch(setup).unwrap();
        super::super::startup_prepare(&store).unwrap();
        assert_eq!(text_of(&store, "SELECT id FROM queued_messages"), expected);
        assert_eq!(text_of(&store, "SELECT id FROM queue_deliveries"), expected);
        assert_eq!(text_of(&store, MESSAGE), "queued");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn queue_ownership_legacy_missing_twin_and_orphan_stay_private() {
    for restored in [Some(false), Some(true), None] {
        let (store, session, root) = collaboration();
        if let Some(held) = restored {
            store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',source_bot_id,target_bot_id,source_session_id,target_session_id,'web','other',text,'queued',1,2,2 FROM bot_messages WHERE id='m'", []).unwrap();
            message_queue::add_as(&store, Some("old"), &session, BOT_WORK, &json!([])).unwrap();
            if held {
                message_queue::mark_returned(&store, "old").unwrap();
                crate::storage::backup::hold_restored(&store);
            }
        }
        for _ in 0..2 { super::super::startup_prepare(&store).unwrap(); }
        if let Some(held) = restored {
            assert_eq!(text_of(&store, "SELECT id FROM queued_messages"), "old");
            assert_eq!(message_queue::is_queue_held(&session), held);
            message_queue::set_queue_held(&session, false);
            let entry = message_queue::take(&store, "old").unwrap();
            assert_eq!(shared_channels::promote_entry(&store, &session, BOT_WORK, Some(&entry.id)), None);
        }
        assert_eq!(shared_channels::promote_entry(&store, &session, BOT_WORK, None), None);
        assert!(clean_end(&store, &session, BOT_WORK, None, PRIVATE, None).is_empty());
        assert_eq!(text_of(&store, MESSAGE), "failed");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn queue_ownership_remove_and_exact_undo() {
    for (id, prompt, status) in [("d", WITH_HISTORY, DELIVERY), ("m", BOT_WORK, MESSAGE)] {
        for changed in [false, true] {
            let (store, session, root) = collaboration();
            let mut entry = message_queue::add_as(&store, Some(id), &session, prompt, &json!([])).unwrap();
            message_queue::remove(&store, id).unwrap();
            let private = format!("{prompt}\n\nDocument context: secret");
            assert_eq!(shared_channels::promote_entry(&store, &session, &private, None), None);
            assert_eq!(text_of(&store, status), "failed");
            if id == "d" { assert_eq!(text_of(&store, "SELECT status FROM bot_shared_channel_messages WHERE id='post'"), "failed"); }
            if changed { entry.text = private; }
            message_queue::restore(&store, &entry).unwrap();
            assert_eq!(text_of(&store, status), if changed { "failed" } else { "queued" });
            let taken = message_queue::take(&store, id).unwrap();
            let request = shared_channels::promote_entry(&store, &session, &taken.text, Some(id));
            assert_eq!(request.is_some(), !changed);
            let updates = clean_end(&store, &session, &taken.text, request.map(Launch::Request), "answer", None);
            assert_eq!(updates.len(), usize::from(!changed && id == "m"));
            assert_eq!(text_of(&store, REPLIES), if !changed && id == "d" { "answer" } else { "" });
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[test]
fn queue_ownership_steer_keeps_original_claim_and_private_edit() {
    let (store, session, root) = collaboration();
    let entry = message_queue::add_as(&store, Some("m"), &session, BOT_WORK, &json!([])).unwrap();
    let request = shared_channels::promote_entry(&store, &session, BOT_WORK, Some("m")).unwrap();
    message_queue::update(&store, "m", PRIVATE, &json!([]), crate::turn_origin::Origin::Attended).unwrap();
    assert!(!message_queue::take_steered(&store, &entry.id, Some(&entry.text)).unwrap());
    assert_eq!(clean_end(&store, &session, BOT_WORK, Some(Launch::Request(request)), "public", None).len(), 1);
    let edited = message_queue::take(&store, &entry.id).unwrap();
    assert_eq!(edited.text, PRIVATE);
    assert_eq!(shared_channels::promote_entry(&store, &session, PRIVATE, Some("m")), None);
    assert!(clean_end(&store, &session, PRIVATE, None, "secret", None).is_empty());
    assert_eq!(text_of(&store, "SELECT result FROM bot_messages WHERE id='m'"), "public");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn identity_reversed_legacy_twins_cannot_swap_channels_or_threads() {
    for direct in [false, true] {
        let (store, session, root) = collaboration();
        let prompt = if direct {
            store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) SELECT 'n',source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,'other',text,'queued',1,2,2 FROM bot_messages WHERE id='m'", []).unwrap();
            BOT_WORK
        } else {
            let writer = text_of(&store, "SELECT bot_id FROM bot_shared_channel_deliveries");
            let other = shared_channels::create(&store, "launch", &[writer]).unwrap();
            store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('other',?1,'user','ship it','queued',2)", [&other.id]).unwrap();
            store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) SELECT 'e',?1,'other',bot_id,session_id,'queued',2,2 FROM bot_shared_channel_deliveries WHERE id='d'", [&other.id]).unwrap();
            CHANNEL_WORK
        };
        for id in ["first", "second"] {
            message_queue::add_as(&store, Some(id), &session, prompt, &json!([])).unwrap();
        }
        let reversed = ["second".into(), "first".into()];
        message_queue::reorder(&store, &session, &reversed).unwrap();
        for _ in 0..2 { super::super::startup_prepare(&store).unwrap(); }
        assert_eq!(message_queue::list(&store, Some(&session)).unwrap().into_iter().map(|e| e.id).collect::<Vec<_>>(), reversed);
        assert_eq!(text_of(&store, if direct { "SELECT group_concat(status) FROM bot_messages" } else { "SELECT group_concat(status) FROM bot_shared_channel_messages" }), "failed,failed");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn identity_private_repeat_with_an_image_cannot_continue_a_hold() {
    for prompt in [CHANNEL_WORK, BOT_WORK, RESUME, MOVED] {
        let (store, session, root) = collaboration();
        let original = if prompt == BOT_WORK { BOT_WORK } else { CHANNEL_WORK };
        let claimed = shared_channels::promote_entry(&store, &session, original, Some(if original == BOT_WORK { "m" } else { "d" })).unwrap();
        run(&store, &session, original, Some(Launch::Request(claimed.clone())), "held", "", None);
        let turn = start(&store, &session, prompt, shared_channels::launch_for(&store, &session, prompt, true, true));
        store.db.execute("INSERT INTO message_attachments(message_id,session_id,id,kind,name,mime,bytes,file,source) VALUES(?1,?2,'private','image','private','image/png',1,'private.png','file')", rusqlite::params![turn,session]).unwrap();
        assert_eq!(shared_channels::ended_request(&store, &session, turn, true), (None, vec![claimed]));
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn identity_private_repeat_without_images_cannot_continue_a_hold() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    run(&store, &session, CHANNEL_WORK, Some(Launch::Request(request)), "held", "", None);
    clean_end(&store, &session, CHANNEL_WORK, None, PRIVATE, None);
    assert_eq!([text_of(&store, DELIVERY), text_of(&store, REPLIES)], ["failed", ""]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn identity_no_entry_never_claims_a_waiting_or_untracked_running_request() {
    let (store, session, root) = collaboration();
    assert_eq!(shared_channels::promote_entry(&store, &session, BOT_WORK, None), None);
    store.db.execute("UPDATE bot_messages SET status='in_progress'", []).unwrap();
    assert!(clean_end(&store, &session, BOT_WORK, None, PRIVATE, None).is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn identity_steer_settles_the_exact_entry_atomically() {
    let (store, session, root) = collaboration();
    for (id, text) in [("d", CHANNEL_WORK), ("m", BOT_WORK)] {
        message_queue::add_as(&store, Some(id), &session, text, &json!([])).unwrap();
    }
    assert!(!message_queue::take_steered(&store, "d", Some("stale")).unwrap());
    assert_eq!(text_of(&store, DELIVERY), "queued");
    store.db.execute_batch("CREATE TRIGGER refuse_failure BEFORE UPDATE ON bot_shared_channel_messages BEGIN SELECT RAISE(ABORT,'refused'); END").unwrap();
    assert!(message_queue::take_steered(&store, "d", Some(CHANNEL_WORK)).is_err());
    assert_eq!(message_queue::list(&store, Some(&session)).unwrap().len(), 2);
    assert_eq!(text_of(&store, DELIVERY), "queued");
    store.db.execute_batch("DROP TRIGGER refuse_failure").unwrap();
    assert!(message_queue::take_steered(&store, "d", Some(CHANNEL_WORK)).unwrap());
    assert_eq!(text_of(&store, "SELECT status FROM bot_shared_channel_messages WHERE id='post'"), "failed");
    assert_eq!(text_of(&store, MESSAGE), "queued");
    assert!(message_queue::take_steered(&store, "m", None).unwrap());
    assert_eq!(text_of(&store, MESSAGE), "failed");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identity_retries_follow_the_saved_turn_only() {
    for retry in ["backup", "reset", "connection", "resume"] {
        let (store, session, root) = collaboration();
        let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
        let held = shared_channels::launching(Some(Launch::Request(request.clone())), async {
            crate::blocking_snapshot(|| {
                let launch = shared_channels::launch_for(&store, &session, CHANNEL_WORK, false, false);
                start(&store, &session, CHANNEL_WORK, launch)
            })
        }).await;
        assert_eq!(shared_channels::ended_request(&store, &session, held, false).0, Some(request.clone()));
        let prompt = match retry { "reset" => RESUME, "connection" => MOVED, _ => CHANNEL_WORK };
        let launch = match retry {
            "backup" => {
                store.db.execute("DELETE FROM messages WHERE id=?1", [held]).unwrap();
                shared_channels::launching(Some(Launch::Backup(held)), async {
                    shared_channels::launch_for(&store, &session, prompt, false, false)
                }).await
            }
            "resume" => None,
            _ => shared_channels::launch_for(&store, &session, prompt, false, retry == "connection"),
        };
        let turn = if retry == "resume" { held } else { start(&store, &session, prompt, launch) };
        assert_eq!(shared_channels::ended_request(&store, &session, turn, false).0, Some(request.clone()), "{retry}");
        // An ordinary send has no retry marker, even a copied connection notice.
        let copied = if retry == "connection" { MOVED } else { CHANNEL_WORK };
        let private = start(&store, &session, copied, shared_channels::launch_for(&store, &session, copied, false, false));
        assert_eq!(shared_channels::ended_request(&store, &session, private, true), (None, vec![request]), "{retry}");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn identity_an_unrelated_launch_cannot_claim_a_promotion_in_flight() {
    let (store, session, root) = collaboration();
    let pending = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    let private = store.start_turn_message(&session, CHANNEL_WORK).unwrap();
    assert_eq!(shared_channels::ended_request(&store, &session, private, true), (None, vec![]));
    shared_channels::launch_failed(&store, &session, &pending);
    assert_eq!(text_of(&store, DELIVERY), "queued");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn identity_backup_cannot_attach_an_unrelated_private_image() {
    let (store, session, root) = collaboration();
    let request = shared_channels::promote_entry(&store, &session, CHANNEL_WORK, Some("d")).unwrap();
    let held = start(&store, &session, CHANNEL_WORK, Some(Launch::Request(request.clone())));
    shared_channels::ended_request(&store, &session, held, false);
    // Local image ids are remembered by session before admission. A racing private
    // launch can have left one there, but bot assignments are always text-only.
    let launch = shared_channels::launching(Some(Launch::Backup(held)), async {
        shared_channels::launch_for(&store, &session, CHANNEL_WORK, true, false)
    }).await;
    let turn = start(&store, &session, CHANNEL_WORK, launch);
    assert_eq!(shared_channels::ended_request(&store, &session, turn, true), (None, vec![request]));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn identity_window_take_and_legacy_image_edits() {
    for (id, images) in [("d", false), ("d", true), ("old", true)] {
        let (store, session, root) = collaboration();
        let attachments = if id == "old" { json!([{"kind":"image","id":"private"}]) } else { json!([]) };
        message_queue::add_as(&store, Some(id), &session, CHANNEL_WORK, &attachments).unwrap();
        let deliver = || shared_channels::launch_for(&store, &session, CHANNEL_WORK, images, true);
        assert!(crate::live_checkpoint::delivering(Some(id.into()), async { deliver() }).await.is_none(), "never taken");
        super::super::startup_prepare(&store).unwrap();
        if id == "old" { assert_eq!(text_of(&store, DELIVERY), "failed"); }
        message_queue::take(&store, id).unwrap();
        let launch = crate::live_checkpoint::delivering(Some(id.into()), async { deliver() }).await;
        clean_end(&store, &session, CHANNEL_WORK, launch, "answer", None);
        assert_eq!(text_of(&store, REPLIES), if images { "" } else { "answer" });
        assert_eq!(text_of(&store, DELIVERY), if images { "failed" } else { "completed" });
        let _ = std::fs::remove_dir_all(root);
    }
}
