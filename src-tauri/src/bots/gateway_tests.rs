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
