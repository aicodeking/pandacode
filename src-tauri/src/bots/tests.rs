use rusqlite::params;
use super::channels::{self, discord, http, slack, telegram, web, whatsapp};
use super::{brief, gateway, guard, schedule, webhooks, *};
use serde_json::json;
use super::shared_channels::Running;

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

struct Fixture {
    store: Store,
    root: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!("pandacode-bots-{}", crate::storage::id()));
    std::fs::create_dir_all(&root).unwrap();
    Fixture { store: Store::open(std::path::Path::new(":memory:")).unwrap(), root }
}

fn input(name: &str) -> BotInput {
    BotInput { name: name.into(), role: "Research assistant".into(), instructions: "Be brief.".into(), provider: "claude".into(), model: "default".into(), mode: "ask".into(), ..Default::default() }
}

fn bot(f: &Fixture) -> Bot {
    create(&f.store, &input("Scout"), &f.root).unwrap()
}

#[test]
fn creates_a_bot_with_its_own_workspace_project() {
    let f = fixture();
    let bot = bot(&f);
    assert_eq!(bot.name, "Scout");
    assert!(!bot.paused);
    assert_eq!(project_ids(&f.store).unwrap(), vec![bot.project_id.clone()]);
    let name: String = f.store.db.query_row("SELECT name FROM projects WHERE id=?1", [&bot.project_id], |r| r.get(0)).unwrap();
    assert_eq!(name, "Scout");
    assert!(std::fs::read_dir(&f.root).unwrap().count() == 1);
    assert_eq!(list(&f.store).unwrap().len(), 1);
    assert_eq!(activity(&f.store, &bot.id, None, 10).unwrap()[0].kind, "created");
}

#[test]
fn rejects_invalid_bot_settings() {
    let f = fixture();
    assert!(create(&f.store, &input("  "), &f.root).is_err());
    let mut bad = input("Scout");
    bad.mode = "yolo".into();
    assert!(create(&f.store, &bad, &f.root).is_err());
}

#[test]
fn memories_dedupe_and_bump_the_brief_version() {
    let f = fixture();
    let bot = bot(&f);
    let first = remember(&f.store, &bot.id, "Prefers metric units", "user").unwrap();
    let again = remember(&f.store, &bot.id, "prefers METRIC units", "bot").unwrap();
    assert_eq!(first.id, again.id);
    assert_eq!(memories(&f.store, &bot.id).unwrap().len(), 1);
    let version = get(&f.store, &bot.id).unwrap().memory_version;
    assert!(version > bot.memory_version);
    forget(&f.store, &bot.id, &first.id).unwrap();
    assert!(get(&f.store, &bot.id).unwrap().memory_version > version);
    assert!(forget(&f.store, &bot.id, &first.id).is_err());
    assert!(remember(&f.store, &bot.id, "   ", "user").is_err());
}

#[test]
fn editing_instructions_rebriefs_threads() {
    let f = fixture();
    let bot = bot(&f);
    let (session, created) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    assert!(created);
    assert_eq!(brief_version_of(&f.store, &session).unwrap(), -1);
    mark_briefed(&f.store, &session, bot.memory_version).unwrap();
    let mut changed = input("Scout");
    changed.instructions = "Be thorough.".into();
    let updated = update(&f.store, &bot.id, &changed).unwrap();
    assert!(updated.memory_version > bot.memory_version);
    let (same, created) = thread_session(&f.store, &updated, DESKTOP, DESKTOP, "Scout · You").unwrap();
    assert_eq!((same.as_str(), created), (session.as_str(), false));
    assert_eq!(owner_of(&f.store, &session).unwrap().unwrap().0.id, bot.id);
}

#[test]
fn bot_profile_mode_waits_for_a_live_harness_console_to_close() {
    let f = fixture();
    let bot = bot(&f);
    let (session, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let task = f.store.session(&session).unwrap();
    let root = f
        .store
        .workspace_root(&task.project_id, Some(&session))
        .unwrap();
    let live = crate::terminal::register_test_harness(&session, &task.mode, &root);
    let mut changed = input("Scout");
    changed.mode = "plan".into();
    let updated = {
        let _gate = crate::task_mode_gate::write();
        update(&f.store, &bot.id, &changed).unwrap()
    };
    assert_eq!(f.store.session(&session).unwrap().mode, task.mode);
    drop(live);
    let _gate = crate::task_mode_gate::write();
    thread_session(&f.store, &updated, DESKTOP, DESKTOP, "Scout · You").unwrap();
    assert_eq!(f.store.session(&session).unwrap().mode, "plan");
}

#[test]
fn a_thread_stays_bound_to_a_task_with_an_unreadable_field() {
    let f = fixture();
    let bot = bot(&f);
    let (session, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    f.store.db.execute("UPDATE sessions SET title=X'FF' WHERE id=?1", [&session]).unwrap();
    // The task exists, so the thread is neither deleted nor rebound to a new conversation; the
    // profile sync refuses it by name instead, as any operational read of the task does.
    let error = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap_err();
    assert!(error.contains("unreadable saved fields: title"), "{error}");
    let (bound, tasks): (String, i64) = f.store
        .db
        .query_row("SELECT (SELECT session_id FROM bot_threads WHERE bot_id=?1),(SELECT COUNT(*) FROM sessions)", [&bot.id], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!((bound.as_str(), tasks), (session.as_str(), 1));
}

#[test]
fn profile_changes_reconfigure_existing_idle_threads() {
    let f = fixture();
    let bot = bot(&f);
    let (session, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let mut changed = input("Scout");
    changed.provider = "codex".into();
    changed.model = "gpt-5".into();
    changed.mode = "plan".into();
    changed.reasoning_effort = "high".into();
    update(&f.store, &bot.id, &changed).unwrap();
    let current = f.store.session(&session).unwrap();
    assert_eq!((current.provider.as_str(), current.model.as_str(), current.mode.as_str()), ("codex", "gpt-5", "plan"));
    assert_eq!(current.reasoning_effort.as_deref(), Some("high"));
}

#[test]
fn startup_reconciles_active_bot_deliveries_as_failed() {
    let f = fixture();
    let source = bot(&f);
    let target = create(&f.store, &input("Partner"), &f.root).unwrap();
    let (source_session, _) = thread_session(&f.store, &source, DESKTOP, "source", "Scout · Source").unwrap();
    let (target_session, _) = thread_session(&f.store, &target, DESKTOP, "target", "Partner · Target").unwrap();
    f.store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) VALUES('delivery',?1,?2,?3,?4,'web','thread','hello','in_progress',1,1,1)", params![source.id,target.id,source_session,target_session]).unwrap();
    let channel = shared_channels::create(&f.store, "launch", std::slice::from_ref(&source.id)).unwrap();
    let message_id = crate::storage::id();
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES(?1,?2,'user','ship it','in_progress',1)", params![message_id,channel.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES('channel-delivery',?1,?2,?3,?4,'in_progress',1,1)", params![channel.id,message_id,source.id,target_session]).unwrap();
    shared_channels::reconcile_in_progress(&f.store).unwrap();
    let direct: String = f.store.db.query_row("SELECT status FROM bot_messages WHERE id='delivery'", [], |row| row.get(0)).unwrap();
    let assigned: String = f.store.db.query_row("SELECT status FROM bot_shared_channel_deliveries WHERE id='channel-delivery'", [], |row| row.get(0)).unwrap();
    let parent: String = f.store.db.query_row("SELECT status FROM bot_shared_channel_messages WHERE id=?1", [&message_id], |row| row.get(0)).unwrap();
    assert_eq!((direct.as_str(), assigned.as_str(), parent.as_str()), ("failed", "failed", "failed"));
}

#[test]
fn reconcile_queued_deliveries_isolates_malformed_post_text_blob() {
    let f = fixture();
    let scout = bot(&f);
    let (session, _) = thread_session(&f.store, &scout, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let channel = shared_channels::create(&f.store, "launch", std::slice::from_ref(&scout.id)).unwrap();
    f.store.db.execute(
        "INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at)
         VALUES('malformed',?1,'user',X'deadbeef','queued',1),
               ('healthy',?1,'user','ship it','queued',2)",
        [&channel.id],
    ).unwrap();
    // The healthy delivery's queue entry was consumed just before the crash.
    f.store.db.execute(
        "INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at)
         VALUES('malformed-delivery',?1,'malformed',?2,?3,'queued',1,1),
               ('healthy-delivery',?1,'healthy',?2,?3,'queued',2,2)",
        params![channel.id,scout.id,session],
    ).unwrap();

    let error = shared_channels::reconcile_in_progress(&f.store).unwrap_err();
    assert!(error.contains("Invalid column type Blob") && error.contains("name: text"), "{error}");
    let statuses = |id| f.store.db.query_row(
        "SELECT d.status,m.status FROM bot_shared_channel_deliveries d
         JOIN bot_shared_channel_messages m ON m.id=d.message_id WHERE d.id=?1",
        [id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ).unwrap();
    assert_eq!(statuses("healthy-delivery"), ("failed".into(), "failed".into()));
    assert_eq!(statuses("malformed-delivery"), ("queued".into(), "queued".into()));
}

#[test]
fn channel_post_status_follows_retries_and_bot_resets() {
    let f = fixture();
    let scout = bot(&f);
    let writer = create(&f.store, &input("Writer"), &f.root).unwrap();
    let (scout_session, _) = thread_session(&f.store, &scout, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let (writer_session, _) = thread_session(&f.store, &writer, DESKTOP, DESKTOP, "Writer · You").unwrap();
    let channel = shared_channels::create(&f.store, "launch", &[scout.id.clone(), writer.id.clone()]).unwrap();
    let parent = |id: &str| f.store.db.query_row("SELECT status FROM bot_shared_channel_messages WHERE id=?1", [id], |row| row.get::<_, String>(0)).unwrap();
    let delivery = |id: &str, message: &str, bot: &str, session: &str, status: &str, created: i64, updated: i64| {
        f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)", params![id,channel.id,message,bot,session,status,created,updated]).unwrap();
    };
    // Stopped at 5, then continued on Writer at 6, which completed: the retry wins.
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('retried',?1,'user','ship it','stopped',1)", [&channel.id]).unwrap();
    delivery("first", "retried", &scout.id, &scout_session, "stopped", 1, 5);
    delivery("second", "retried", &writer.id, &writer_session, "completed", 6, 8);
    shared_channels::settle_posts(&f.store, &["retried".into()]).unwrap();
    assert_eq!(parent("retried"), "completed");
    // Resetting the bot doing the work leaves the post stopped, so it can be continued.
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('open',?1,'user','draft it','in_progress',9)", [&channel.id]).unwrap();
    delivery("working", "open", &scout.id, &scout_session, "in_progress", 9, 9);
    reset(&f.store, &scout.id).unwrap();
    assert_eq!(parent("open"), "stopped");
}

#[test]
fn failed_channel_posts_stay_failed_until_a_retry_and_queue_takes_promote_their_delivery() {
    let f = fixture();
    let scout = bot(&f);
    let writer = create(&f.store, &input("Writer"), &f.root).unwrap();
    let (scout_session, _) = thread_session(&f.store, &scout, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let (writer_session, _) = thread_session(&f.store, &writer, DESKTOP, DESKTOP, "Writer · You").unwrap();
    let channel = shared_channels::create(&f.store, "launch", &[scout.id.clone(), writer.id.clone()]).unwrap();
    let parent = |id: &str| f.store.db.query_row("SELECT status FROM bot_shared_channel_messages WHERE id=?1", [id], |row| row.get::<_, String>(0)).unwrap();
    let delivery = |id: &str, bot: &str, session: &str, status: &str, created: i64, updated: i64| {
        f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES(?1,?2,'post',?3,?4,?5,?6,?7)", params![id,channel.id,bot,session,status,created,updated]).unwrap();
    };
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('post',?1,'user','ship it','in_progress',10)", [&channel.id]).unwrap();
    // One post to two bots shares its fan-out time: Scout's early failure is not hidden by Writer.
    delivery("scout", &scout.id, &scout_session, "failed", 10, 11);
    delivery("writer", &writer.id, &writer_session, "completed", 10, 20);
    shared_channels::settle_posts(&f.store, &["post".into()]).unwrap();
    assert_eq!(parent("post"), "failed");
    // A retry made after the failure wins once it completes.
    delivery("retry", &scout.id, &scout_session, "completed", 21, 30);
    shared_channels::settle_posts(&f.store, &["post".into()]).unwrap();
    assert_eq!(parent("post"), "completed");

    // Taking a queued assignment from the queue marks it in progress at once, so Stop sees it.
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('queued',?1,'user','draft it','queued',40)", [&channel.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES('waiting',?1,'queued',?2,?3,'queued',40,40)", params![channel.id,writer.id,writer_session]).unwrap();
    assert_eq!(shared_channels::promote_taken(&f.store, &writer_session, "Work requested in #other:\n\ndraft it"), None);
    assert_eq!(shared_channels::promote_taken(&f.store, &writer_session, "Work requested in #launch:\n\ndraft it\n\nBrief"), Some(Running::Delivery("waiting".into())));
    let waiting = Running::Delivery("waiting".into());
    assert!(!shared_channels::delivery_stopped(&f.store, &waiting));
    f.store.db.execute("UPDATE bot_shared_channel_deliveries SET status='stopped' WHERE id='waiting'", []).unwrap();
    assert!(shared_channels::delivery_stopped(&f.store, &waiting));
}

#[test]
fn promoted_posts_recover_after_a_restart_and_launches_credit_their_own_request() {
    let f = fixture();
    let scout = bot(&f);
    let writer = create(&f.store, &input("Writer"), &f.root).unwrap();
    let (writer_session, _) = thread_session(&f.store, &writer, DESKTOP, DESKTOP, "Writer · You").unwrap();
    let channel = shared_channels::create(&f.store, "launch", std::slice::from_ref(&writer.id)).unwrap();
    let status = |table: &str, id: &str| f.store.db.query_row(&format!("SELECT status FROM {table} WHERE id=?1"), [id], |row| row.get::<_, String>(0)).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('post',?1,'user','draft it','queued',1)", [&channel.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES('d',?1,'post',?2,?3,'queued',1,1)", params![channel.id,writer.id,writer_session]).unwrap();
    // Promotion moves the post with its delivery, so a restart can settle it.
    assert_eq!(shared_channels::promote_taken(&f.store, &writer_session, "Work requested in #launch:\n\ndraft it"), Some(Running::Delivery("d".into())));
    assert_eq!(status("bot_shared_channel_messages", "post"), "in_progress");
    shared_channels::reconcile_in_progress(&f.store).unwrap();
    assert_eq!((status("bot_shared_channel_deliveries", "d"), status("bot_shared_channel_messages", "post")), ("failed".into(), "failed".into()));
    // A queued delivery whose queue entry was taken before the restart is settled too.
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('lost',?1,'user','test it','queued',2)", [&channel.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES('l',?1,'lost',?2,?3,'queued',2,2)", params![channel.id,writer.id,writer_session]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('kept',?1,'user','ship it','queued',3)", [&channel.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES('k',?1,'kept',?2,?3,'queued',3,3)", params![channel.id,writer.id,writer_session]).unwrap();
    crate::message_queue::add(&f.store, &writer_session, "Work requested in #launch:\n\nship it", &json!([])).unwrap();
    shared_channels::reconcile_in_progress(&f.store).unwrap();
    assert_eq!((status("bot_shared_channel_messages", "lost"), status("bot_shared_channel_messages", "kept")), ("failed".into(), "queued".into()));
    // Two requests wait for Writer; the turn that launches marks only its own request running.
    let (scout_session, _) = thread_session(&f.store, &scout, DESKTOP, DESKTOP, "Scout · You").unwrap();
    for (id, text) in [("first", "one"), ("second", "two")] {
        f.store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'desktop','desktop',?6,'queued',1,1,1)", params![id,scout.id,writer.id,scout_session,writer_session,text]).unwrap();
    }
    assert_eq!(shared_channels::promote_taken(&f.store, &writer_session, "Message from Scout:\n\ntwo"), Some(Running::Message("second".into())));
    assert_eq!((status("bot_messages", "first"), status("bot_messages", "second")), ("queued".into(), "in_progress".into()));
    // A turn that fails to launch puts its request back to queued, with its post.
    shared_channels::launch_failed(&f.store, &writer_session, &Running::Message("second".into()));
    assert_eq!(status("bot_messages", "second"), "queued");
    let promoted = shared_channels::promote_taken(&f.store, &writer_session, "Work requested in #launch:\n\nship it").unwrap();
    assert_eq!((status("bot_shared_channel_deliveries", "k"), status("bot_shared_channel_messages", "kept")), ("in_progress".into(), "in_progress".into()));
    shared_channels::launch_failed(&f.store, &writer_session, &promoted);
    assert_eq!((status("bot_shared_channel_deliveries", "k"), status("bot_shared_channel_messages", "kept")), ("queued".into(), "queued".into()));
    // A deleted channel is preview only until it is restored.
    shared_channels::set_archived(&f.store, &channel.id, true).unwrap();
    assert!(shared_channels::update(&f.store, &channel.id, "renamed", std::slice::from_ref(&writer.id), None).is_err());
    shared_channels::set_archived(&f.store, &channel.id, false).unwrap();
    assert!(shared_channels::update(&f.store, &channel.id, "renamed", std::slice::from_ref(&writer.id), None).is_ok());
}

#[test]
fn assignments_carry_recent_channel_history() {
    let f = fixture();
    let scout = bot(&f);
    let channel = shared_channels::create(&f.store, "launch", std::slice::from_ref(&scout.id)).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('ask',?1,'user','find the bug','completed',1)", [&channel.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,author_bot_id,text,created_at) VALUES('answer',?1,'reply',?2,'It is in\n parse()',2)", params![channel.id,scout.id]).unwrap();
    f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES('now',?1,'user','fix it','in_progress',3)", [&channel.id]).unwrap();
    assert_eq!(shared_channels::recent_history(&f.store, &channel.id, "now").unwrap(), "- You: find the bug\n- Scout: It is in parse()");
    assert_eq!(shared_channels::recent_history(&f.store, &channel.id, "ask").unwrap().lines().count(), 2);
}

#[test]
fn channel_history_returns_the_latest_page() {
    let f = fixture();
    let scout = bot(&f);
    let channel = shared_channels::create(&f.store, "launch", std::slice::from_ref(&scout.id)).unwrap();
    for at in 1..=5 {
        f.store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,created_at) VALUES(?1,?2,'reply',?3,?4)", params![format!("m{at}"),channel.id,format!("reply {at}"),at]).unwrap();
    }
    let page = shared_channels::detail(&f.store, &channel.id, 3).unwrap();
    assert!(page.has_more);
    assert_eq!(page.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["m3", "m4", "m5"]);
    let all = shared_channels::detail(&f.store, &channel.id, 5).unwrap();
    assert!(!all.has_more && all.messages.len() == 5);
}

#[test]
fn reset_wipes_conversations_memories_schedules_and_activity() {
    let f = fixture();
    let bot = bot(&f);
    let (session, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "t").unwrap();
    remember(&f.store, &bot.id, "Lives in Lisbon", "user").unwrap();
    let schedule_input = schedule::ScheduleInput { prompt: "Check the inbox".into(), kind: "interval".into(), interval_minutes: Some(60), ..Default::default() };
    schedule::create(&f.store, &bot.id, &schedule_input, "user", 0).unwrap();
    reset(&f.store, &bot.id).unwrap();
    assert!(memories(&f.store, &bot.id).unwrap().is_empty());
    assert!(schedule::list(&f.store, &bot.id).unwrap().is_empty());
    assert!(threads(&f.store, &bot.id).unwrap().is_empty());
    assert!(f.store.session(&session).is_err());
    assert!(activity(&f.store, &bot.id, None, 10).unwrap().iter().all(|a| a.kind == "reset"));
}

#[test]
fn delete_removes_the_bot_and_its_channels() {
    let f = fixture();
    let bot = bot(&f);
    let channel = channels::add(&f.store, &bot.id, &channels::ChannelInput { kind: "web".into(), ..Default::default() }).unwrap();
    assert_eq!(channels::web_token(&f.store, &channel.id).map(|token| token.len()), Some(64));
    assert!(channel.secrets.is_empty(), "the web link is not a keychain secret");
    assert!(!serde_json::to_string(&channel).unwrap().contains(&channels::web_token(&f.store, &channel.id).unwrap()), "the link token never reaches the webview through channel data");
    delete(&f.store, &bot.id).unwrap();
    assert!(get(&f.store, &bot.id).is_err());
    assert!(channels::get(&f.store, &channel.id).is_err());
    assert!(channels::web_token(&f.store, &channel.id).is_none());
}

#[test]
fn glob_rules_match_whole_text_and_substrings() {
    assert!(guard::matches("npm test*", "npm test -- --watch"));
    assert!(!guard::matches("npm test*", "run npm test"));
    assert!(guard::matches("*deploy*", "Run the deploy script"));
    assert!(guard::matches("a*b*c", "aXXbYYc"));
    assert!(!guard::matches("a*b*c", "aXXbYY"));
    assert!(guard::matches("git status", "Run: git status --short"));
    assert!(!guard::matches("", "anything"));
}

#[test]
fn deny_beats_allow_and_dangerous_actions_always_ask() {
    let f = fixture();
    let bot = bot(&f);
    assert_eq!(guard::decide(&f.store, &bot.id, "ls -la").unwrap(), guard::Decision::Ask);
    guard::add_rule(&f.store, &bot.id, "*", "allow").unwrap_err();
    guard::add_rule(&f.store, &bot.id, "ls*", "allow").unwrap();
    guard::add_rule(&f.store, &bot.id, "git*", "allow").unwrap();
    assert_eq!(guard::decide(&f.store, &bot.id, "ls -la").unwrap(), guard::Decision::Allow);
    assert_eq!(guard::decide(&f.store, &bot.id, "git push --force origin main").unwrap(), guard::Decision::Ask);
    guard::add_rule(&f.store, &bot.id, "ls -la", "deny").unwrap();
    assert_eq!(guard::decide(&f.store, &bot.id, "ls -la").unwrap(), guard::Decision::Deny);
    assert_eq!(guard::pattern_for("npm run build --prod\nmore"), "npm run build*");
    assert_eq!(guard::pattern_for("ls"), "ls");
}

#[test]
fn channel_approval_requires_the_prompt_number() {
    assert_eq!(gateway::parse_command("yes #42", true), gateway::Command::Approve(42, true, false));
    assert_eq!(gateway::parse_command("Always #42.", true), gateway::Command::Approve(42, true, true));
    assert_eq!(gateway::parse_command("no #42", false), gateway::Command::Approve(42, false, false));
    assert_eq!(gateway::parse_command("yes", true), gateway::Command::ApprovalNumberRequired);
    assert_eq!(gateway::parse_command("yes", false), gateway::Command::Message);
    assert_eq!(gateway::parse_command("/STOP", false), gateway::Command::Stop);
    assert_eq!(gateway::parse_command("/new", false), gateway::Command::NewThread);
    assert_eq!(gateway::parse_command("/help", false), gateway::Command::Help);
}

#[test]
fn new_conversation_keeps_bot_design_policy_on_the_previous_team() {
    let f = fixture();
    let mut profile = input("Scout");
    profile.mode = "full".into();
    let bot = create(&f.store, &profile, &f.root).unwrap();
    let (lead, _) = thread_session(&f.store, &bot, "web", "thread", "Before /new").unwrap();
    let worker = f.store.create_session(&bot.project_id, "claude", "default", "full").unwrap();
    f.store.db.execute(
        "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker',?2)",
        params![lead, worker.id],
    ).unwrap();
    detach_thread(&f.store, &lead).unwrap();
    let (fresh, created) = thread_session(&f.store, &bot, "web", "thread", "After /new").unwrap();
    assert!(created);
    assert_ne!(fresh, lead);
    assert!(owner_of(&f.store, &lead).unwrap().is_none());
    for sid in [&lead, &worker.id, &fresh] {
        assert_eq!(owner_through_team(&f.store, sid).unwrap().unwrap().id, bot.id, "bot Design policy for {sid}");
    }
}

/// A bot over an in-memory app state, so the kill switch can be run against it.
struct StopFixture {
    state: AppState,
    bot: Bot,
    root: std::path::PathBuf,
}

impl Drop for StopFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl StopFixture {
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.state.store.lock().unwrap()
    }
}

fn stop_fixture() -> StopFixture {
    let root = std::env::temp_dir().join(format!("pandacode-bots-stop-{}", crate::storage::id()));
    std::fs::create_dir_all(&root).unwrap();
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let bot = create(&store, &input("Scout"), &root).unwrap();
    StopFixture {
        state: AppState {
            store: std::sync::Arc::new(std::sync::Mutex::new(store)),
            agents: std::sync::Arc::new(std::sync::Mutex::new(Default::default())),
            terminals: std::sync::Arc::new(std::sync::Mutex::new(Default::default())),
            shutdown: std::sync::atomic::AtomicU8::new(0),
        },
        bot,
        root,
    }
}

/// Registers a running agent for `session`, as a launch does, and returns what it is sent.
fn running_agent(state: &AppState, session: &str) -> tokio::sync::mpsc::UnboundedReceiver<crate::providers::RunInput> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    state.agents.lock().unwrap().insert(session.to_owned(), crate::RunningAgent::new(tx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))));
    rx
}

/// A saved team led by `lead` with one running worker, in the given team status. The lead has
/// no agent of its own, as between architect turns while its workers run.
fn saved_team(store: &Store, lead: &str, worker: &str, status: &str) {
    let content = json!({
        "sessionId": lead,
        "config": {"workers": [{"id": "w1", "name": "Worker", "provider": "claude", "model": "default"}], "maxParallel": 1, "maxRounds": 1, "maxAssignments": 1, "workspace": "shared", "summaryLimit": 1000},
        "status": status,
        "round": 1,
        "revision": 1,
        "workers": [{
            "id": "worker-1", "sessionId": worker, "name": "Review the artboards", "profileId": "w1", "provider": "claude", "model": "default",
            "status": "running", "assignment": "Review the artboards", "summary": "", "dependsOn": [], "files": [], "attempt": 1, "createdAt": 0, "updatedAt": 0
        }],
        "updatedAt": 0
    });
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", params![lead, content.to_string()]).unwrap();
    store.db.execute("INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker-1',?2)", params![lead, worker]).unwrap();
}

#[test]
fn stop_bot_stops_a_team_whose_lead_is_idle() {
    let f = stop_fixture();
    let bot = f.bot.clone();
    let (lead, _) = thread_session(&f.store(), &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let worker = f.store().create_session(&bot.project_id, "claude", "default", "full").unwrap().id;
    saved_team(&f.store(), &lead, &worker, "running");
    // A resting team (its lead answered without delegating) and an idle conversation have nothing to stop.
    let (resting, _) = thread_session(&f.store(), &bot, "web", "resting", "Resting").unwrap();
    let resting_worker = f.store().create_session(&bot.project_id, "claude", "default", "full").unwrap().id;
    saved_team(&f.store(), &resting, &resting_worker, "ready");
    let (_idle, _) = thread_session(&f.store(), &bot, "web", "idle", "Idle").unwrap();
    // Between architect turns only the worker's run is alive: the lead is in no registry.
    let mut worker_rx = running_agent(&f.state, &worker);
    assert!(!f.state.agents.lock().unwrap().contains_key(&lead));
    assert_eq!(gateway::stop_targets(&f.state, &bot.id).unwrap(), vec![lead.clone()]);
    // Stopped as the desktop Stop button stops a team: the team pauses and its workers are signalled.
    let team = crate::architect::control_state(&f.state, &lead, "stop").unwrap();
    assert_eq!(team.status, "paused");
    assert_eq!(team.workers[0].status, "stopped");
    assert!(matches!(worker_rx.try_recv(), Ok(crate::providers::RunInput::Stop)), "the worker's run was not stopped");
    // The kill switch sends every target through `stop_session`, with no agent-registry gate left.
    let source = include_str!("gateway.rs");
    let stop_bot = &source[source.find("pub(crate) async fn stop_bot(").unwrap()..];
    let stop_bot = &stop_bot[..stop_bot.find("\n}\n").unwrap()];
    assert!(stop_bot.contains("stop_targets(") && stop_bot.contains("crate::stop_session("));
    assert!(!stop_bot.contains("contains_key"), "a target is stopped whether or not it has an agent");
}

#[test]
fn stop_bot_and_pause_stop_a_detached_new_conversation() {
    let f = stop_fixture();
    let bot = f.bot.clone();
    let (detached, _) = thread_session(&f.store(), &bot, "web", "thread", "Before /new").unwrap();
    detach_thread(&f.store(), &detached).unwrap();
    assert!(threads(&f.store(), &bot.id).unwrap().is_empty(), "/new freed the channel address");
    assert_eq!(owned_sessions(&f.store(), &bot.id).unwrap(), vec![detached.clone()]);
    // A detached conversation that is running is stopped, though no channel thread names it.
    let mut rx = running_agent(&f.state, &detached);
    assert_eq!(gateway::stop_targets(&f.state, &bot.id).unwrap(), vec![detached.clone()]);
    f.state.agents.lock().unwrap()[&detached].send(crate::providers::RunInput::Stop).unwrap();
    assert!(matches!(rx.try_recv(), Ok(crate::providers::RunInput::Stop)));
    // So is one that leads a working team without an agent of its own.
    let (lead, _) = thread_session(&f.store(), &bot, "web", "thread", "After /new").unwrap();
    detach_thread(&f.store(), &lead).unwrap();
    let worker = f.store().create_session(&bot.project_id, "claude", "default", "full").unwrap().id;
    saved_team(&f.store(), &lead, &worker, "running");
    assert_eq!(gateway::stop_targets(&f.state, &bot.id).unwrap(), vec![detached.clone(), lead.clone()]);
    // An idle detached conversation is left alone.
    f.state.agents.lock().unwrap().remove(&detached);
    assert_eq!(gateway::stop_targets(&f.state, &bot.id).unwrap(), vec![lead.clone()]);
    // Pause is the kill switch and then the flag.
    let source = include_str!("../bots.rs");
    let pause = &source[source.find("pub async fn bot_set_paused(").unwrap()..];
    let pause = &pause[..pause.find("pub async fn bot_reset(").unwrap()];
    assert!(pause.find("gateway::stop_bot(").unwrap() < pause.find(" set_paused(").unwrap());
    set_paused(&f.store(), &bot.id, true).unwrap();
    assert!(get(&f.store(), &bot.id).unwrap().paused);
}

#[test]
fn reset_and_delete_remove_detached_new_conversations() {
    let f = fixture();
    let bot = bot(&f);
    let (detached, _) = thread_session(&f.store, &bot, "web", "thread", "Before /new").unwrap();
    detach_thread(&f.store, &detached).unwrap();
    let rows = |store: &Store| store.db.query_row("SELECT COUNT(*) FROM bot_detached_threads WHERE bot_id=?1", [&bot.id], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(rows(&f.store), 1);
    reset(&f.store, &bot.id).unwrap();
    assert_eq!(rows(&f.store), 0, "reset removes the detached rows with their conversations");
    assert!(f.store.session(&detached).is_err());
    assert!(owned_sessions(&f.store, &bot.id).unwrap().is_empty());
    // Nothing cascades from `bots` to the detached rows by bot: delete removes them with the bot.
    let (detached, _) = thread_session(&f.store, &bot, "web", "thread", "Before /new again").unwrap();
    detach_thread(&f.store, &detached).unwrap();
    assert_eq!(rows(&f.store), 1);
    delete(&f.store, &bot.id).unwrap();
    assert_eq!(f.store.db.query_row("SELECT COUNT(*) FROM bot_detached_threads", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    assert!(f.store.session(&detached).is_err());
}

#[test]
fn profile_changes_reach_detached_new_conversations() {
    let f = fixture();
    let bot = bot(&f);
    let (detached, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    detach_thread(&f.store, &detached).unwrap();
    let mut changed = input("Scout");
    changed.provider = "codex".into();
    changed.model = "gpt-5".into();
    update(&f.store, &bot.id, &changed).unwrap();
    let current = f.store.session(&detached).unwrap();
    assert_eq!((current.provider.as_str(), current.model.as_str()), ("codex", "gpt-5"));
}

#[test]
fn schedules_compute_their_next_local_run() {
    // Thursday 1970-01-01 10:00 UTC, no offset.
    let thursday = 10 * 60 * MINUTE;
    assert_eq!(schedule::next_run("interval", Some(30), None, thursday, 0), Some(thursday + 30 * MINUTE));
    assert_eq!(schedule::next_run("interval", Some(1), None, thursday, 0), None);
    assert_eq!(schedule::next_run("daily", None, Some("09:00"), thursday, 0), Some(DAY + 9 * 60 * MINUTE));
    assert_eq!(schedule::next_run("daily", None, Some("11:30"), thursday, 0), Some(11 * 60 * MINUTE + 30 * MINUTE));
    // Friday 10:00 -> weekdays at 09:00 skips the weekend to Monday.
    let friday = DAY + thursday;
    assert_eq!(schedule::next_run("weekdays", None, Some("09:00"), friday, 0), Some(4 * DAY + 9 * 60 * MINUTE));
    // A +2h zone: 09:00 local is 07:00 UTC.
    assert_eq!(schedule::next_run("daily", None, Some("09:00"), thursday, 2 * 60 * MINUTE), Some(DAY + 7 * 60 * MINUTE));
    assert_eq!(schedule::next_run("daily", None, Some("25:00"), thursday, 0), None);
}

#[test]
fn schedules_validate_and_advance() {
    let f = fixture();
    let bot = bot(&f);
    let once = schedule::ScheduleInput { title: "Reminder".into(), prompt: "Remind me to stretch".into(), kind: "once".into(), run_at: Some(10 * MINUTE), ..Default::default() };
    let created = schedule::create(&f.store, &bot.id, &once, "bot", 0).unwrap();
    assert_eq!(created.created_by, "bot");
    let empty = schedule::ScheduleInput { kind: "daily".into(), time_of_day: Some("09:00".into()), ..Default::default() };
    assert!(schedule::create(&f.store, &bot.id, &empty, "user", 0).is_err());
    let (due, _) = schedule::due(&f.store, 11 * MINUTE).unwrap();
    assert_eq!(due.len(), 1);
    schedule::advance(&f.store, &due[0], 11 * MINUTE).unwrap();
    let after = &schedule::list(&f.store, &bot.id).unwrap()[0];
    assert!(!after.enabled, "one-off schedules turn off after running");
    assert!(schedule::due(&f.store, 20 * MINUTE).unwrap().0.is_empty());
}

#[test]
fn paused_bots_skip_heartbeats() {
    let f = fixture();
    let mut with_heartbeat = input("Watcher");
    with_heartbeat.heartbeat_minutes = 60;
    let bot = create(&f.store, &with_heartbeat, &f.root).unwrap();
    let due_at = bot.next_heartbeat_at.unwrap();
    assert_eq!(schedule::due(&f.store, due_at + 1).unwrap().1.len(), 1);
    set_paused(&f.store, &bot.id, true).unwrap();
    assert!(schedule::due(&f.store, due_at + 1).unwrap().1.is_empty());
}

#[test]
fn brief_carries_identity_memories_and_channel_etiquette() {
    let f = fixture();
    let bot = bot(&f);
    remember(&f.store, &bot.id, "Works at Acme\nin sales", "user").unwrap();
    let text = brief::compose(&get(&f.store, &bot.id).unwrap(), &memories(&f.store, &bot.id).unwrap(), "telegram", "Ana");
    assert!(text.starts_with("\n\nBot brief:\nYou are Scout, Research assistant"));
    assert!(text.contains("- Works at Acme in sales"));
    assert!(text.contains("phone chat app"));
    assert!(text.contains("from Ana"));
    assert!(brief::compose(&bot, &[], "schedule", "").contains(gateway::NOTHING));
}

#[test]
fn channels_require_their_secrets_and_valid_kinds() {
    let f = fixture();
    let bot = bot(&f);
    let missing = channels::ChannelInput { kind: "telegram".into(), ..Default::default() };
    assert!(channels::add(&f.store, &bot.id, &missing).unwrap_err().contains("token"));
    let unknown = channels::ChannelInput { kind: "fax".into(), ..Default::default() };
    assert!(channels::add(&f.store, &bot.id, &unknown).is_err());
    let whatsapp_bad = channels::ChannelInput { kind: "whatsapp".into(), config: json!({"phoneNumberId": "abc"}), ..Default::default() };
    assert!(channels::add(&f.store, &bot.id, &whatsapp_bad).is_err());
    let telegram = channels::ChannelInput { kind: "telegram".into(), label: "Phone".into(), secrets: [("token".to_owned(), "123:abc".to_owned())].into(), ..Default::default() };
    let channel = channels::add(&f.store, &bot.id, &telegram).unwrap();
    assert_eq!(channel.secrets, vec!["token".to_owned()]);
    assert_eq!(channels::list(&f.store, &bot.id).unwrap().len(), 1);
    let serialized = serde_json::to_string(&channel).unwrap();
    assert!(!serialized.contains("123:abc"), "secrets never leave native code");
}

#[test]
fn pairing_codes_are_stable_until_decided() {
    let f = fixture();
    let bot = bot(&f);
    let telegram = channels::ChannelInput { kind: "telegram".into(), secrets: [("token".to_owned(), "1:x".to_owned())].into(), ..Default::default() };
    let channel = channels::add(&f.store, &bot.id, &telegram).unwrap();
    let code = channels::request_pairing(&f.store, &channel.id, "42", "Ana").unwrap().unwrap();
    assert_eq!(code.len(), 4);
    assert_eq!(channels::request_pairing(&f.store, &channel.id, "42", "Ana").unwrap().unwrap(), code);
    assert!(!channels::is_approved(&f.store, &channel.id, "42").unwrap());
    channels::decide_pairing(&f.store, &channel.id, "42", "approved").unwrap();
    assert!(channels::is_approved(&f.store, &channel.id, "42").unwrap());
    channels::decide_pairing(&f.store, &channel.id, "42", "blocked").unwrap();
    assert!(channels::request_pairing(&f.store, &channel.id, "42", "Ana").unwrap().is_none());
    assert!(channels::decide_pairing(&f.store, &channel.id, "42", "maybe").is_err());
    assert_eq!(channels::pairings(&f.store, &bot.id).unwrap()[0].status, "blocked");
    assert_eq!(channels::direct_thread("discord", "42"), "dm:42");
}

#[test]
fn long_replies_split_on_natural_boundaries() {
    let text = format!("{}\n\n{}", "a".repeat(30), "b".repeat(30));
    assert_eq!(channels::chunks(&text, 40), vec!["a".repeat(30), "b".repeat(30)]);
    let words = "word ".repeat(30);
    let parts = channels::chunks(&words, 32);
    assert!(parts.iter().all(|part| part.chars().count() <= 32 && !part.ends_with(' ')));
    assert_eq!(parts.join(" ").split_whitespace().count(), 30);
    assert_eq!(channels::chunks("ünïcödé".repeat(10).as_str(), 7).len(), 10);
    assert!(channels::chunks("   ", 10).is_empty());
}

#[test]
fn telegram_answers_private_chats_mentions_and_replies() {
    let private = json!({"text": "hello", "chat": {"type": "private"}, "from": {"id": 1}});
    assert_eq!(telegram::addressed_text(&private, "scout_bot", 99).as_deref(), Some("hello"));
    let group = json!({"text": "hello all", "chat": {"type": "group"}});
    assert_eq!(telegram::addressed_text(&group, "scout_bot", 99), None);
    let mention = json!({"text": "@Scout_Bot what's up", "chat": {"type": "group"}});
    assert_eq!(telegram::addressed_text(&mention, "scout_bot", 99).as_deref(), Some("what's up"));
    let reply = json!({"text": "and then?", "chat": {"type": "supergroup"}, "reply_to_message": {"from": {"id": 99}}});
    assert_eq!(telegram::addressed_text(&reply, "scout_bot", 99).as_deref(), Some("and then?"));
    let command = json!({"text": "/stop@scout_bot", "chat": {"type": "group"}});
    assert_eq!(telegram::addressed_text(&command, "scout_bot", 99).as_deref(), Some("/stop"));
}

#[test]
fn slack_handles_mentions_in_threads_and_direct_messages() {
    let mention = json!({"type": "app_mention", "user": "U1", "channel": "C1", "ts": "1.2", "text": "<@B1> summarize"});
    assert_eq!(slack::inbound(&mention, "B1"), Some(("U1".into(), "C1|1.2".into(), "summarize".into())));
    let threaded = json!({"type": "app_mention", "user": "U1", "channel": "C1", "ts": "1.3", "thread_ts": "1.0", "text": "<@B1> more"});
    assert_eq!(slack::inbound(&threaded, "B1").unwrap().1, "C1|1.0");
    let direct = json!({"type": "message", "channel_type": "im", "user": "U1", "channel": "D1", "ts": "2", "text": "hi"});
    assert_eq!(slack::inbound(&direct, "B1").unwrap().1, "D1");
    let channel_message = json!({"type": "message", "channel_type": "channel", "user": "U1", "channel": "C1", "ts": "3", "text": "hi"});
    assert_eq!(slack::inbound(&channel_message, "B1"), None);
    let own = json!({"type": "message", "channel_type": "im", "bot_id": "B1", "channel": "D1", "ts": "4", "text": "echo"});
    assert_eq!(slack::inbound(&own, "B1"), None);
}

#[test]
fn discord_answers_dms_and_mentions_but_not_bots() {
    let dm = json!({"author": {"id": "7", "username": "ana"}, "channel_id": "55", "content": "hi"});
    assert_eq!(discord::inbound(&dm, "1"), Some(("7".into(), "ana".into(), "55".into(), "hi".into())));
    let guild = json!({"guild_id": "9", "author": {"id": "7", "username": "ana"}, "channel_id": "55", "content": "hi", "mentions": []});
    assert_eq!(discord::inbound(&guild, "1"), None);
    let mentioned = json!({"guild_id": "9", "author": {"id": "7", "global_name": "Ana"}, "channel_id": "55", "content": "<@1> status", "mentions": [{"id": "1"}]});
    assert_eq!(discord::inbound(&mentioned, "1").unwrap().3, "status");
    let bot = json!({"author": {"id": "8", "bot": true}, "channel_id": "55", "content": "hi"});
    assert_eq!(discord::inbound(&bot, "1"), None);
}

#[test]
fn whatsapp_checks_signatures_and_reads_text_messages() {
    use hmac::{Hmac, Mac};
    let body = br#"{"entry":[{"changes":[{"value":{"contacts":[{"wa_id":"351900","profile":{"name":"Ana"}}],"messages":[{"from":"351900","type":"text","text":{"body":"hello"}},{"from":"351900","type":"image"}]}}]}]}"#;
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(b"app-secret").unwrap();
    mac.update(body);
    let signature: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert!(whatsapp::signature_valid("app-secret", body, &format!("sha256={signature}")));
    assert!(!whatsapp::signature_valid("other", body, &format!("sha256={signature}")));
    assert!(!whatsapp::signature_valid("app-secret", body, &signature));
    let payload: serde_json::Value = serde_json::from_slice(body).unwrap();
    assert_eq!(whatsapp::messages(&payload), vec![("351900".into(), "Ana".into(), "hello".into())]);
}

#[test]
fn local_server_parses_requests_and_guards_hosts() {
    let request = http::parse_head("GET /api/chat/abc/events?after=12&x=a%20b+c HTTP/1.1\r\nHost: 127.0.0.1:47321\r\nAuthorization: Bearer t0k").unwrap();
    assert_eq!(request.path, "/api/chat/abc/events");
    assert_eq!(request.query["after"], "12");
    assert_eq!(request.query["x"], "a b c");
    assert_eq!(request.bearer(), Some("t0k"));
    assert!(request.loopback_host());
    let rebound = http::parse_head("GET / HTTP/1.1\r\nHost: evil.example:47321").unwrap();
    assert!(!rebound.loopback_host());
    assert!(http::parse_head("garbage").is_none());
    assert!(http::same("abc", "abc") && !http::same("abc", "abd") && !http::same("abc", "ab"));
    assert_eq!(web::visible("hi\n\nBot brief:\nYou are Scout"), "hi");
    assert_eq!(preview("**hi**\n\nBot brief:\nYou are Scout"), "hi");
    assert_eq!(web::new_token().len(), 64);
    assert_eq!(web::page("not a channel!").status, 404);
    let engine = http::Response::markdown_engine();
    assert_eq!((engine.status, engine.content_type), (200, "text/javascript; charset=utf-8"));
    assert!(std::str::from_utf8(&engine.body).unwrap().trim_end().ends_with("export default createMd4cModule;"));
}

#[test]
fn only_registered_bot_tools_skip_approval() {
    assert!(super::tools::self_scoped("pandacode_bot_remember"));
    assert!(super::tools::self_scoped("pandacode_bot_notify"));
    assert!(!super::tools::self_scoped("pandacode_bot_anything_else"));
    assert!(!super::tools::self_scoped("pandacode_open_browser"));
    assert!(super::tools::catalog().iter().all(|tool| tool["name"].as_str().is_some_and(super::tools::self_scoped)));
}

#[test]
fn setup_catches_misplaced_and_truncated_tokens_before_any_request() {
    let input = |kind: &str, secrets: &[(&str, &str)], config: serde_json::Value| channels::ChannelInput { kind: kind.into(), config, secrets: secrets.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(), ..Default::default() };
    assert!(channels::check_format(&input("telegram", &[("token", "123456789:AAE1234567890abcdefghijklmnopqrstu")], json!({}))).is_ok());
    assert!(channels::check_format(&input("telegram", &[("token", "123456789")], json!({}))).unwrap_err().contains("BotFather"));
    assert!(channels::check_format(&input("slack", &[("token", "xapp-1"), ("app_token", "xoxb-1")], json!({}))).unwrap_err().contains("swapped"));
    assert!(channels::check_format(&input("slack", &[("token", "xoxp-1"), ("app_token", "xapp-1")], json!({}))).unwrap_err().contains("xoxb-"));
    assert!(channels::check_format(&input("slack", &[("token", "xoxb-1"), ("app_token", "xapp-1")], json!({}))).is_ok());
    assert!(channels::check_format(&input("discord", &[("token", "client-secret")], json!({}))).unwrap_err().contains("Reset Token"));
    assert!(channels::check_format(&input("discord", &[("token", &format!("{}.{}.{}", "a".repeat(24), "b".repeat(6), "c".repeat(38)))], json!({}))).is_ok());
    assert!(channels::check_format(&input("whatsapp", &[], json!({"phoneNumberId": "+351 912"}))).unwrap_err().contains("not the phone number"));
    assert!(discord::invite_url("123").starts_with("https://discord.com/oauth2/authorize?client_id=123&scope=bot&permissions="));
}

#[test]
fn whatsapp_gets_a_shown_verify_token_and_settings_are_validated() {
    let f = fixture();
    let bot = bot(&f);
    let whatsapp = channels::ChannelInput { kind: "whatsapp".into(), config: json!({"phoneNumberId": "123456"}), secrets: [("access_token".to_owned(), "EAAG".to_owned()), ("signing_secret".to_owned(), "s3cret".to_owned())].into(), ..Default::default() };
    let channel = channels::add(&f.store, &bot.id, &whatsapp).unwrap();
    assert!(channel.config["verifyToken"].as_str().unwrap().starts_with("pandacode-"));
    assert_eq!(channel.secrets, vec!["access_token".to_owned(), "signing_secret".to_owned()]);
    let configured = channels::configure(&f.store, &channel.id, &json!({"publicUrl": "https://quiet-river.trycloudflare.com/"})).unwrap();
    assert!(configured.config.get("publicUrl").is_none());
    let legacy = json!({"publicUrl": " https://quiet-river.trycloudflare.com/ "});
    let urls = channels::public_urls(&legacy);
    assert_eq!(urls.len(), 1);
    assert_eq!(urls[0].kind, "custom");
    assert!(urls[0].default);
    assert_eq!(urls[0].url, "https://quiet-river.trycloudflare.com");
    assert_eq!(channels::public_urls(&configured.config), urls);
    assert!(channels::configure(&f.store, &channel.id, &json!({"publicUrl": "http://insecure.example"})).is_err());
    assert!(channels::configure(&f.store, &channel.id, &json!({"publicUrl": "https://user:pw@example.com"})).is_err());
    for url in ["https://example.com?token=1", "https://example.com/chat/", "https://example.com#fragment"] {
        assert_eq!(channels::configure(&f.store, &channel.id, &json!({"publicUrl": url})).unwrap_err(), "Use the https:// address your tunnel or Tailscale shows, without a path or query.");
    }
    assert!(channels::configure(&f.store, &channel.id, &json!({"remote": true})).is_err(), "remote access is a web chat setting");
    let web = channels::add(&f.store, &bot.id, &channels::ChannelInput { kind: "web".into(), ..Default::default() }).unwrap();
    assert_eq!(channels::configure(&f.store, &web.id, &json!({"remote": true})).unwrap().config["remote"], true);
    assert!(channels::configure(&f.store, &web.id, &json!({"secret_names": "[]"})).is_err());
}

#[test]
fn more_than_one_external_address_can_be_saved_with_one_default() {
    let f = fixture();
    let bot = bot(&f);
    let channel = channels::add(&f.store, &bot.id, &channels::ChannelInput { kind: "web".into(), ..Default::default() }).unwrap();
    let entries = json!([
        {"id": "tail", "kind": "tailscale", "label": "Private", "url": " https://bot.example.ts.net/ ", "default": true},
        {"id": "cloud", "kind": "cloudflared", "label": "Public", "url": "https://quiet-river.trycloudflare.com", "default": false}
    ]);
    let saved = channels::configure(&f.store, &channel.id, &json!({"publicUrls": entries})).unwrap();
    let mut expected = entries.clone();
    expected[0]["url"] = json!("https://bot.example.ts.net");
    assert_eq!(saved.config["publicUrls"], expected);
    assert_eq!(serde_json::to_value(channels::public_urls(&saved.config)).unwrap(), expected);
    assert_eq!(channels::default_public_url(&saved.config).unwrap().id, "tail");
    for host in ["127.0.0.1", "127.0.0.1:47321", "localhost", "LOCALHOST.:80", "::1", "[::1]", "[::1]:47321", "bot.example.ts.net", "BOT.EXAMPLE.TS.NET.:443", "quiet-river.trycloudflare.com:443"] {
        assert!(channels::web::host_allowed(&saved.config, host), "{host}");
    }
    for host in ["unknown.example", "bot.example.ts.net.evil.example", "", "localhost.evil.example"] {
        assert!(!channels::web::host_allowed(&saved.config, host), "{host}");
    }
    let no_default = json!([{"url": "https://one.example"}, {"url": "https://two.example"}]);
    let saved = channels::configure(&f.store, &channel.id, &json!({"publicUrls": no_default})).unwrap();
    assert_eq!(saved.config["publicUrls"][0], json!({"id": "one.example", "kind": "custom", "label": "one.example", "url": "https://one.example", "default": true}));
    assert_eq!(saved.config["publicUrls"][1]["default"], false);
    let mut two_defaults = entries.clone();
    two_defaults[1]["default"] = json!(true);
    assert_eq!(channels::configure(&f.store, &channel.id, &json!({"publicUrls": two_defaults})).unwrap_err(), "Only one address can be the default.");
    for second in ["https://one.example/", "https://ONE.example:8443", "https://one.example."] {
        assert_eq!(channels::configure(&f.store, &channel.id, &json!({"publicUrls": [{"url": "https://one.example"}, {"url": second}]})).unwrap_err(), "That address is already saved.");
    }
    for url in ["", "http://example.com", "https://user:pw@example.com", "https://example.com?x=1", "https://example.com/path/", "https://example.com/path/..", "https://example.com#fragment"] {
        assert!(channels::configure(&f.store, &channel.id, &json!({"publicUrls": [{"url": url}]})).is_err(), "{url}");
    }
    for invalid in [json!({}), json!([null]), json!([{"url": "https://one.example", "kind": "other"}]), json!([{"url": "https://one.example", "default": "true"}]), json!([{"url": "https://one.example", "id": "x".repeat(65)}]), json!([{"url": "https://one.example", "id": "same"}, {"url": "https://two.example", "id": "same"}]), json!(vec![json!({"url": "https://one.example"}); 11])] {
        assert!(channels::configure(&f.store, &channel.id, &json!({"publicUrls": invalid})).is_err());
    }
    let longest = "L".repeat(120);
    let saved = channels::configure(&f.store, &channel.id, &json!({"publicUrls": [{"url": "https://one.example", "label": longest}]})).unwrap();
    assert_eq!(channels::public_urls(&saved.config)[0].label, longest);
    assert_eq!(channels::configure(&f.store, &channel.id, &json!({"publicUrls": [{"url": "https://one.example", "label": "L".repeat(121)}]})).unwrap_err(), "Keep each label to at most 120 characters.");
    assert_eq!(channels::public_urls(&json!({"publicUrls": [{"url": "https://one.example", "label": "é".repeat(500)}]}))[0].label.chars().count(), 120, "a stored label is read back capped");
    let malformed = json!({"publicUrls": [null, {"url": "http://bad.example"}, {"url": "https://one.example"}, {"url": "https://one.example/"}, {"url": "https://two.example", "default": true}]});
    assert_eq!(channels::public_urls(&malformed).len(), 2);
    assert_eq!(channels::default_public_url(&malformed).unwrap().id, "two.example");
    assert_eq!(channels::default_public_url(&json!({"publicUrls": no_default})).unwrap().id, "one.example");
    assert_eq!(channels::public_urls(&json!({"publicUrls": [null], "publicUrl": "https://legacy.example/"}))[0].kind, "custom");
    assert!(channels::default_public_url(&json!({})).is_none());
    let replaced = channels::configure(&f.store, &channel.id, &json!({"publicUrl": "https://replacement.example"})).unwrap();
    assert_eq!(channels::public_urls(&replaced.config).len(), 1);
    assert!(replaced.config.get("publicUrl").is_none());
    let cleared = channels::configure(&f.store, &channel.id, &json!({"publicUrls": []})).unwrap();
    assert!(channels::public_urls(&cleared.config).is_empty());
}

#[test]
fn tunnel_candidates_use_the_real_port_and_only_the_tools_present() {
    // Nothing installed: no step at all, so the guide says to install one.
    assert!(channels::tunnel_candidates(47321, false, false).is_empty());
    // Only Tailscale: one stable candidate whose command carries the actual port.
    let tailscale = channels::tunnel_candidates(47321, true, false);
    assert_eq!(tailscale.len(), 1);
    assert_eq!(tailscale[0].id, "tailscale");
    assert!(tailscale[0].stable, "a serve name survives a restart");
    assert_eq!(tailscale[0].command, "tailscale serve --bg 47321");
    // The fallback port reaches the command, since a tunnel to 47321 would forward to nothing.
    assert_eq!(channels::tunnel_candidates(50999, true, false)[0].command, "tailscale serve --bg 50999");
    assert_eq!(channels::tunnel_candidates(50999, false, true)[0].command, "cloudflared tunnel --url http://127.0.0.1:50999");
    // A quick tunnel's address changes every start, which the guide warns about.
    let cloudflared = channels::tunnel_candidates(47321, false, true);
    assert!(!cloudflared[0].stable);
    // Both installed: both offered, Tailscale first as the stable one.
    let both = channels::tunnel_candidates(47321, true, true);
    assert_eq!(both.iter().map(|c| c.id).collect::<Vec<_>>(), vec!["tailscale", "cloudflared"]);
}

#[test]
fn summaries_name_the_desktop_conversation_once_it_exists() {
    let f = fixture();
    let bot = bot(&f);
    assert_eq!(summaries(&f.store).unwrap()[0].desktop_session, None);
    let (session, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    thread_session(&f.store, &bot, "channel", "chat", "Scout · Ana").unwrap();
    let json = serde_json::to_value(&summaries(&f.store).unwrap()[0]).unwrap();
    assert_eq!(json["desktopSession"], session.as_str());
    assert_eq!(json["name"], "Scout", "bot fields stay at the top level");
}

#[test]
fn summaries_carry_a_one_line_preview_of_the_latest_message() {
    let f = fixture();
    let bot = bot(&f);
    assert!(summaries(&f.store).unwrap()[0].last_message.is_none());
    let (session, _) = thread_session(&f.store, &bot, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let insert = |role: &str, content: &str, at: i64| {
        f.store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,?2,?3,?4)", params![session, role, content, at]).unwrap();
    };
    insert("user", "What changed today?", 10);
    insert("assistant", "## Done\n\nInbox at **zero**.   Two `replies` ready.", 20);
    insert("system", "Run finished", 30);
    let json = serde_json::to_value(&summaries(&f.store).unwrap()[0]).unwrap();
    assert_eq!(json["lastMessage"]["role"], "assistant");
    assert_eq!(json["lastMessage"]["text"], "Done Inbox at zero. Two replies ready.");
    assert_eq!(json["lastMessage"]["at"], 20);
    insert("user", &"x".repeat(400), 40);
    let long = summaries(&f.store).unwrap()[0].last_message.clone().unwrap();
    assert_eq!(long.role, "user");
    assert!(long.text.chars().count() <= 161, "previews stay short");
}

#[test]
fn schema_version_includes_bots() {
    let f = fixture();
    let version: i64 = f.store.db.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, crate::storage::SCHEMA_VERSION);
}

#[test]
fn profile_settings_default_save_and_validate() {
    let f = fixture();
    let created = bot(&f);
    assert_eq!((created.color.as_str(), created.fallback_mode.as_str(), created.while_working.as_str()), ("", "ask", "queue"));
    assert!(created.notify && !created.show_plan && created.backup_models.is_empty());
    let mut next = input("Scout");
    next.color = "#3B82F6".into();
    next.reasoning_effort = "high".into();
    next.backup_models = vec![BackupModel { provider: "codex".into(), model: "gpt-5".into() }];
    next.fallback_mode = "auto".into();
    next.notify = Some(false);
    next.while_working = "steer".into();
    next.show_plan = true;
    let saved = update(&f.store, &created.id, &next).unwrap();
    assert_eq!(saved.color, "#3b82f6");
    assert_eq!(saved.backup_models, next.backup_models);
    assert_eq!((saved.fallback_mode.as_str(), saved.while_working.as_str(), saved.reasoning_effort.as_str()), ("auto", "steer", "high"));
    assert!(!saved.notify && saved.show_plan);
    assert_eq!(saved.memory_version, created.memory_version + 1, "the plan rule is part of the brief");
    assert!(brief::compose(&saved, &[], "desktop", "").contains("short plan"));
    let (session, _) = thread_session(&f.store, &saved, DESKTOP, DESKTOP, "Scout · You").unwrap();
    assert_eq!(f.store.session(&session).unwrap().reasoning_effort.as_deref(), Some("high"));
    for bad in [
        BotInput { color: "red".into(), ..input("Scout") },
        BotInput { fallback_mode: "never".into(), ..input("Scout") },
        BotInput { while_working: "drop".into(), ..input("Scout") },
        BotInput { reasoning_effort: "max; drop".into(), ..input("Scout") },
        BotInput { backup_models: vec![BackupModel { provider: "nope".into(), model: "x".into() }], ..input("Scout") },
        BotInput { backup_models: (0..5).map(|i| BackupModel { provider: "codex".into(), model: format!("m{i}") }).collect(), ..input("Scout") },
    ] {
        assert!(update(&f.store, &created.id, &bad).is_err());
    }
}

#[test]
fn upgrade_adds_profile_columns_to_older_bot_tables() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL); INSERT INTO bots VALUES('b','Old');").unwrap();
    upgrade(&db).unwrap();
    upgrade(&db).unwrap();
    let (notify, plan, backups, working): (bool, bool, String, String) =
        db.query_row("SELECT notify,show_plan,backup_models,while_working FROM bots", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
    assert!(notify && !plan);
    assert_eq!((backups.as_str(), working.as_str()), ("[]", "queue"));
    for table in ["bot_detached_threads", "bot_shared_channels", "bot_shared_channel_members", "bot_shared_channel_messages", "bot_shared_channel_deliveries", "bot_messages"] {
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)", [table], |r| r.get(0)).unwrap();
        assert!(exists, "upgrade creates {table}");
    }
}

#[test]
fn has_bot_column_and_upgrade_schema_are_case_insensitive() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL, COLOR TEXT NOT NULL DEFAULT '', PROJECT_ID TEXT);
         INSERT INTO bots VALUES('b', 'Old', '#112233', 'proj');",
    ).unwrap();
    assert!(has_bot_column(&db, "color").unwrap());
    assert!(has_bot_column(&db, "COLOR").unwrap());
    assert!(has_bot_column(&db, "Color").unwrap());
    assert!(has_bot_column(&db, "project_id").unwrap());
    assert!(!has_bot_column(&db, "notify").unwrap());

    upgrade_schema(&db).unwrap();
    upgrade_schema(&db).unwrap();
    upgrade(&db).unwrap();

    for (column, _) in ADDED_COLUMNS {
        assert!(has_bot_column(&db, column).unwrap(), "missing bots.{column}");
    }
    let color: String = db.query_row("SELECT color FROM bots WHERE id='b'", [], |r| r.get(0)).unwrap();
    assert_eq!(color, "#112233");
    let has_project_index: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='bots_project')",
        [],
        |r| r.get(0),
    ).unwrap();
    assert!(has_project_index, "bots_project created when PROJECT_ID exists in uppercase");
}

#[test]
fn partial_v25_bot_activity_does_not_block_added_columns() {
    // Direct upgrade_schema + upgrade on a partial-v25 DB lacking bot_activity.bot_id
    // and lacking all 7 ADDED_COLUMNS on bots.
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL);
         CREATE TABLE bot_activity(id INTEGER PRIMARY KEY);
         INSERT INTO bots VALUES('b', 'Legacy');
         INSERT INTO bot_activity VALUES(1);",
    ).unwrap();

    upgrade_schema(&db).unwrap();
    for (column, _) in ADDED_COLUMNS {
        assert!(has_bot_column(&db, column).unwrap(), "upgrade_schema missing bots.{column}");
    }
    upgrade(&db).unwrap();
    for (column, _) in ADDED_COLUMNS {
        assert!(has_bot_column(&db, column).unwrap(), "upgrade missing bots.{column}");
    }
    for index in ["bot_memories_bot", "bot_schedules_due", "bot_messages_target", "bot_shared_channel_deliveries_message"] {
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)", [index], |r| r.get(0)).unwrap();
        assert!(exists, "buildable index {index} should be created");
    }
    for blocked in ["bot_activity_bot", "bot_activity_model_switch"] {
        let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)", [blocked], |r| r.get(0)).unwrap();
        assert!(!exists, "blocked index {blocked} should be skipped without failing");
    }

    // startup_prepare on a Store with the same partial-v25 shape preserves all 7 ADDED_COLUMNS
    // in the committed transaction even though bot_activity_bot / bot_activity_model_switch fail.
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    store.db.execute_batch(
        "PRAGMA foreign_keys=OFF;
         DROP TABLE bots;
         CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL);
         DROP TABLE bot_activity;
         CREATE TABLE bot_activity(id INTEGER PRIMARY KEY);
         DROP INDEX IF EXISTS bot_memories_bot;
         DROP INDEX IF EXISTS bot_shared_channel_deliveries_message;
         PRAGMA foreign_keys=ON;",
    ).unwrap();
    startup_prepare(&store).unwrap();
    for (column, _) in ADDED_COLUMNS {
        assert!(has_bot_column(&store.db, column).unwrap(), "startup_prepare missing bots.{column}");
    }
    for index in ["bot_memories_bot", "bot_shared_channel_deliveries_message"] {
        let exists: bool = store.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)", [index], |r| r.get(0)).unwrap();
        assert!(exists, "startup_prepare should create buildable index {index}");
    }
    for blocked in ["bot_activity_bot", "bot_activity_model_switch"] {
        let exists: bool = store.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)", [blocked], |r| r.get(0)).unwrap();
        assert!(!exists, "startup_prepare should skip blocked index {blocked}");
    }
}

#[test]
fn shared_channel_routing_uses_lead_and_limits_mentions_to_two_members() {
    let members = vec!["scout".to_owned(), "writer".to_owned(), "ledger".to_owned()];
    assert_eq!(shared_channels::route_recipients(&members, Some("scout"), &[]).unwrap(), ["scout"]);
    assert_eq!(shared_channels::route_recipients(&members, Some("scout"), &["writer".into(), "ledger".into()]).unwrap(), ["writer", "ledger"]);
    assert!(shared_channels::route_recipients(&members, Some("scout"), &["scout".into(), "writer".into(), "ledger".into()]).is_err());
    assert!(shared_channels::route_recipients(&members, Some("missing"), &[]).is_err());
    assert!(shared_channels::route_recipients(&members, Some("scout"), &["outsider".into()]).is_err());
}

#[test]
fn shared_channel_persists_members_and_archive_state() {
    let f = fixture();
    let scout = bot(&f);
    let mut writer_input = input("Writer"); writer_input.name = "Writer".into();
    let writer = create(&f.store, &writer_input, &f.root).unwrap();
    let channel = shared_channels::create(&f.store, "launch", &[scout.id.clone(), writer.id.clone()]).unwrap();
    assert_eq!(channel.lead_bot_id.as_deref(), Some(scout.id.as_str()));
    let updated = shared_channels::update(&f.store, &channel.id, "launch", std::slice::from_ref(&writer.id), Some(&writer.id)).unwrap();
    assert_eq!(updated.lead_bot_id.as_deref(), Some(writer.id.as_str()));
    shared_channels::set_archived(&f.store, &channel.id, true).unwrap();
    let detail = shared_channels::detail(&f.store, &channel.id, shared_channels::HISTORY_PAGE).unwrap();
    assert!(detail.channel.archived);
    assert_eq!(detail.channel.member_ids, [writer.id]);
}

#[test]
fn a_bot_update_carries_its_hop_depth_into_the_next_turn_only() {
    let f = fixture();
    let scout = bot(&f);
    let writer = create(&f.store, &input("Writer"), &f.root).unwrap();
    let (source_session, _) = thread_session(&f.store, &scout, DESKTOP, DESKTOP, "Scout · You").unwrap();
    let (target_session, _) = thread_session(&f.store, &writer, DESKTOP, DESKTOP, "Writer · You").unwrap();
    f.store.db.execute(
        "INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,result,depth,created_at,updated_at) VALUES('collab',?1,?2,?3,?4,'desktop','desktop','Review this','completed','Looks good',2,10,20)",
        rusqlite::params![scout.id,writer.id,source_session,target_session],
    ).unwrap();
    f.store.message(&source_session, "user", "Update from Writer:\n\nLooks good").unwrap();
    assert_eq!(shared_channels::current_hop_depth(&f.store, &source_session).unwrap(), 2);
    f.store.message(&source_session, "user", "A new request from me").unwrap();
    assert_eq!(shared_channels::current_hop_depth(&f.store, &source_session).unwrap(), 0);
}

/// Talks to the real services with made-up credentials: proves the requests are well-formed
/// and that each rejection becomes a message a person can act on. No account needed.
/// cargo test --lib bots::tests::live_services_reject_fake_credentials_clearly -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn live_services_reject_fake_credentials_clearly() {
    let input = |kind: &str, secrets: &[(&str, &str)], config: serde_json::Value| channels::ChannelInput { kind: kind.into(), config, secrets: secrets.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(), ..Default::default() };
    let telegram = channels::verify(&input("telegram", &[("token", "123456789:AAE_fake_token_for_pandacode_tests_00")], json!({}))).await.unwrap_err();
    println!("telegram: {telegram}");
    assert!(telegram.contains("Telegram rejected the bot token"), "{telegram}");
    let slack = channels::verify(&input("slack", &[("token", "xoxb-1234567890123-1234567890123-abcdefghijklmnopqrstuvwx"), ("app_token", "xapp-1-A0000000000-1234567890123-abcdef")], json!({}))).await.unwrap_err();
    println!("slack: {slack}");
    assert!(slack.contains("Slack didn't accept the bot token"), "{slack}");
    let discord = channels::verify(&input("discord", &[("token", &format!("{}.{}.{}", "MTA".repeat(8), "Gabcde", "x".repeat(38)))], json!({}))).await.unwrap_err();
    println!("discord: {discord}");
    assert!(discord.contains("Discord rejected the bot token"), "{discord}");
    let whatsapp = channels::verify(&input("whatsapp", &[("access_token", "EAAG_fake_token")], json!({"phoneNumberId": "123456789012345"}))).await.unwrap_err();
    println!("whatsapp: {whatsapp}");
    assert!(whatsapp.contains("Meta rejected the access token") || whatsapp.starts_with("WhatsApp:"), "{whatsapp}");
}

#[test]
fn soul_persists_apart_from_instructions_and_rebriefs_when_changed() {
    let f = fixture();
    let plain = bot(&f);
    assert_eq!(plain.soul, "");
    let brief_text = brief::compose(&plain, &[], DESKTOP, "");
    assert!(!brief_text.contains("Personality"), "a bot without a soul keeps today's brief");

    let mut with_soul = input("Leo");
    with_soul.role = "Chief of staff".into();
    with_soul.goals = "Make sure I don't miss a ship date.".into();
    with_soul.soul = "# Leo\nDry wit, loyal, blunt under pressure.".into();
    let leo = create(&f.store, &with_soul, &f.root).unwrap();
    let saved = get(&f.store, &leo.id).unwrap();
    assert_eq!(saved.soul, "# Leo\nDry wit, loyal, blunt under pressure.");
    assert_eq!(saved.instructions, "Be brief.");
    let text = brief::compose(&saved, &[], DESKTOP, "");
    let (instructions, personality) = (text.find("Instructions from the user:").unwrap(), text.find("Personality (soul, from the user):").unwrap());
    assert!(instructions < personality);
    assert!(text[personality..].contains("Dry wit, loyal"));
    assert!(!text[instructions..personality].contains("Dry wit"));
    assert!(text.contains("never grants tools, permissions, credentials or authority"));

    let (session, _) = thread_session(&f.store, &saved, DESKTOP, DESKTOP, "Leo · You").unwrap();
    mark_briefed(&f.store, &session, saved.memory_version).unwrap();
    let same = update(&f.store, &leo.id, &with_soul).unwrap();
    assert_eq!(same.memory_version, saved.memory_version, "saving unchanged settings keeps the brief");
    with_soul.soul = String::new();
    let removed = update(&f.store, &leo.id, &with_soul).unwrap();
    assert!(removed.memory_version > saved.memory_version);
    assert_eq!(removed.soul, "");
    assert!(!brief::compose(&removed, &[], DESKTOP, "").contains("Personality"));
}

#[test]
fn oversized_soul_is_refused() {
    let f = fixture();
    let mut big = input("Leo");
    big.soul = "a".repeat(MAX_SOUL + 1);
    assert!(create(&f.store, &big, &f.root).unwrap_err().contains("64 KB"));
    big.soul = "a".repeat(MAX_SOUL);
    assert_eq!(create(&f.store, &big, &f.root).unwrap().soul.len(), MAX_SOUL);
}

#[test]
fn soul_migration_keeps_existing_bots() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL); INSERT INTO bots VALUES('b','Scout');").unwrap();
    migrate_soul(&db).unwrap();
    migrate_soul(&db).unwrap();
    let (name, soul): (String, String) = db.query_row("SELECT name, soul FROM bots", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((name.as_str(), soul.as_str()), ("Scout", ""));
}

#[test]
fn capabilities_persist_as_references_and_rebrief() {
    let f = fixture();
    let a = bot(&f);
    let b = create(&f.store, &input("Other"), &f.root).unwrap();
    let saved = set_capabilities(&f.store, &a.id, &["review".into(), "review".into(), "deploy".into()], &["github".into()]).unwrap();
    assert_eq!((saved.skills.clone(), saved.mcp.clone()), (vec!["review".to_string(), "deploy".into()], vec!["github".to_string()]));
    assert!(saved.memory_version > a.memory_version);
    assert_eq!(get(&f.store, &a.id).unwrap().skills, saved.skills, "persisted");
    assert!(get(&f.store, &b.id).unwrap().skills.is_empty(), "same harness, separate selections");
    assert!(set_capabilities(&f.store, &a.id, &["../x".into()], &[]).is_err());
    // Editing the profile keeps the references.
    assert_eq!(update(&f.store, &a.id, &input("Scout")).unwrap().skills, saved.skills);
    assert!(brief::compose(&saved, &[], DESKTOP, "").contains("MCP servers chosen for this bot: github"));
}

#[test]
fn capability_migration_keeps_existing_bots() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL); INSERT INTO bots VALUES('b','Scout');").unwrap();
    migrate_capabilities(&db).unwrap();
    migrate_capabilities(&db).unwrap();
    let (skills, mcp): (String, String) = db.query_row("SELECT skills, mcp FROM bots", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((skills.as_str(), mcp.as_str()), ("[]", "[]"));
    db.query_row("SELECT COUNT(*) FROM bot_tasks", [], |r| r.get::<_, i64>(0)).unwrap();
}

#[test]
fn project_tasks_get_their_own_bot_brief_and_skill_union() {
    let f = fixture();
    let library_dir = f.root.join("library");
    let library = crate::skills::Library::new(library_dir, f.root.join("home"));
    let source = || crate::skills::Source { kind: "folder".into(), location: "x".into(), git_ref: None, commit: None };
    for name in ["review", "lint"] {
        library.import(crate::skills::Kind::Skill, vec![("SKILL.md".into(), format!("---\nname: {name}\ndescription: {name} things\n---\nDo {name}.\n").into_bytes())], name, source()).unwrap();
    }
    let checkout = f.root.join("project");
    std::fs::create_dir_all(&checkout).unwrap();
    let project = f.store.add_project(&checkout).unwrap();
    library.activate("lint", "kimi", crate::skills::Scope::Project, Some(&f.store.workspace_root(&project.id, None).unwrap()), false).unwrap();
    let reviewer = set_capabilities(&f.store, &bot(&f).id, &["review".into()], &[]).unwrap();
    let mut other_input = input("Writer");
    other_input.instructions = "Write docs.".into();
    let writer = create(&f.store, &other_input, &f.root).unwrap();

    // Two tasks share one checkout with different bots, and a third has none.
    let one = f.store.create_session(&project.id, "kimi", "default", "ask").unwrap();
    let two = f.store.create_session(&project.id, "kimi", "default", "ask").unwrap();
    let plain = f.store.create_session(&project.id, "kimi", "default", "ask").unwrap();
    assign_task(&f.store, &one.id, Some(&reviewer.id)).unwrap();
    assign_task(&f.store, &two.id, Some(&writer.id)).unwrap();
    assert!(assign_task(&f.store, &one.id, Some("missing")).is_err());

    let first = task_brief(&f.store, Some(&library), &one.id).unwrap().unwrap();
    assert!(first.contains("You are Scout") && first.contains("Do review.") && first.contains("Do lint."), "union of bot and project skills");
    assert_eq!(first.matches("### review").count(), 1);
    assert!(!first.contains("pandacode_bot_remember"), "bot tools are not registered in project tasks");
    assert_eq!(task_brief(&f.store, Some(&library), &one.id).unwrap(), None, "the brief goes with the first message only");
    let second = task_brief(&f.store, Some(&library), &two.id).unwrap().unwrap();
    assert!(second.contains("You are Writer") && !second.contains("Do review."), "tasks stay isolated");
    assert_eq!(task_brief(&f.store, Some(&library), &plain.id).unwrap(), None);
    assert!(!checkout.join(".claude").exists(), "nothing is written into the shared checkout");

    let links = task_links(&f.store).unwrap();
    assert_eq!((links[&one.id].as_str(), links[&two.id].as_str(), links.len()), (reviewer.id.as_str(), writer.id.as_str(), 2));
    assign_task(&f.store, &one.id, None).unwrap();
    assert_eq!(task_bot(&f.store, &one.id).unwrap(), None);
    // A bot's own conversation is never relinked to another bot.
    let (thread, _) = thread_session(&f.store, &writer, DESKTOP, DESKTOP, "x").unwrap();
    assert!(assign_task(&f.store, &thread, Some(&reviewer.id)).is_err());
}

#[test]
fn a_team_saved_after_the_early_check_refuses_the_turn_and_clears_its_images() {
    let f = fixture();
    let bot = bot(&f);
    let task = f.store.create_session(&bot.project_id, "claude", "default", "ask").unwrap();
    // The early check in `start_or_queue` passed: no team yet, so the images are remembered.
    assert!(gateway::claim_turn(&f.store, &bot, &task.id, "hi").is_ok());
    super::failover::remember_images(&task.id, &["img-1".to_string()]);
    f.store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,'{}')", [&task.id]).unwrap();
    assert_eq!(gateway::claim_turn(&f.store, &bot, &task.id, "hi").unwrap_err(), gateway::TEAM_NEEDS_FULL_BOT);
    assert_eq!(super::failover::remembered_images(&task.id), None);
}

#[test]
fn an_unreadable_team_refuses_the_turn_without_promoting_its_request_or_keeping_images() {
    let f = fixture();
    let mut bot = bot(&f);
    bot.mode = "full".into();
    let scout = create(&f.store, &input("Scout"), &f.root).unwrap();
    let task = f.store.create_session(&bot.project_id, "claude", "default", "ask").unwrap();
    f.store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) VALUES('m',?1,?2,?3,?3,'desktop','desktop','do it','queued',1,1,1)", params![scout.id, bot.id, task.id]).unwrap();
    f.store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,'not json')", [&task.id]).unwrap();
    super::failover::remember_images(&task.id, &["img-1".to_string()]);
    assert!(gateway::claim_turn(&f.store, &bot, &task.id, "Message from Scout:\n\ndo it").unwrap_err().starts_with("Invalid saved team"));
    assert_eq!(super::failover::remembered_images(&task.id), None);
    let status: String = f.store.db.query_row("SELECT status FROM bot_messages WHERE id='m'", [], |row| row.get(0)).unwrap();
    assert_eq!(status, "queued", "the request stays queued for the next turn");
    // Once the team row is readable the same request is promoted.
    f.store.db.execute("DELETE FROM architect_teams WHERE session_id=?1", [&task.id]).unwrap();
    let (is_team, request) = gateway::claim_turn(&f.store, &bot, &task.id, "Message from Scout:\n\ndo it").unwrap();
    assert_eq!((is_team, request), (false, Some(shared_channels::Running::Message("m".into()))));
}

/// A Full-access bot's team worker asking for a Design write, with a running worker the
/// channel answer must reach. Returns the bot, its lead conversation, the worker task, the
/// app state holding the worker's run, and that run's approval list and input.
fn worker_request(f: &Fixture, channel: &str) -> (Bot, String, String, crate::AppState, PendingRun) {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let mut profile = input("Scout");
    profile.mode = "full".into();
    let bot = create(&store, &profile, &f.root).unwrap();
    let (lead, _) = thread_session(&store, &bot, channel, "chat-1", "Scout · Ana").unwrap();
    let worker = store.create_session(&bot.project_id, "claude", "default", "full").unwrap().id;
    store.db.execute(
        "INSERT INTO architect_workers(parent_session_id,worker_id,session_id) VALUES(?1,'worker',?2)",
        params![lead, worker],
    ).unwrap();
    let state = crate::AppState {
        store: std::sync::Arc::new(std::sync::Mutex::new(store)),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let agent = crate::RunningAgent::new(tx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let run = PendingRun { worker: worker.clone(), run_id: agent.run_id.clone(), approvals: agent.approvals.clone(), rx };
    crate::run_requests::lock_agents(&state.agents).unwrap().insert(worker.clone(), agent);
    (bot, lead, worker, state, run)
}

struct PendingRun {
    worker: String,
    run_id: String,
    approvals: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    rx: tokio::sync::mpsc::UnboundedReceiver<crate::providers::RunInput>,
}

impl PendingRun {
    /// Registers the harness request `id` as waiting on this run, as the event sink does.
    fn waiting(&self, id: &str) -> String {
        let scoped = format!("{}:{id}", self.run_id);
        self.approvals.lock().unwrap().insert(scoped.clone());
        scoped
    }

    /// Sends a decision to this run the way `answer` does once the request is claimed.
    fn answer(&self, state: &crate::AppState, request_id: &str, approved: bool) {
        let agents = crate::run_requests::lock_agents(&state.agents).unwrap();
        agents.get(&self.worker).unwrap().respond_approval(&state.store, &self.worker, request_id.to_owned(), approved).unwrap();
    }
}

/// What `approval_requested` does with a request, without the app handle it needs to send.
fn offered(state: &crate::AppState, worker: &str, lead: &str, request_id: &str, text: &str) -> gateway::Routed {
    let routed = {
        let store = state.store.lock().unwrap();
        gateway::route_approval(&store, worker, request_id, text, false, true).unwrap()
    };
    if let gateway::Routed::Asked(offered) = &routed {
        assert!(gateway::register_channel_approval(state, lead, offered.approval.clone()), "the worker's live request is published to the lead's channel");
    }
    routed
}

fn claim(state: &crate::AppState, bot: &Bot, lead: &str, number: i64, approved: bool) -> Result<gateway::ClaimedAnswer> {
    let store = state.store.lock().unwrap();
    gateway::claim_answer(&store, bot, lead, number, approved)
}

fn waiting(lead: &str) -> Vec<i64> {
    gateway::waiting_approvals(lead).into_iter().map(|approval| approval.number).collect()
}

#[test]
fn a_team_workers_design_write_is_offered_to_the_owning_bots_channel_and_answered_there() {
    let f = fixture();
    let (bot, lead, worker, state, mut run) = worker_request(&f, "telegram");
    let live = run.waiting("7");
    assert!(owner_of(&state.store.lock().unwrap(), &worker).unwrap().is_none(), "the worker is not a bot thread itself");

    let gateway::Routed::Asked(offered) = offered(&state, &worker, &lead, &live, "Allow pandacode_design_write?") else { panic!("a Design write needs a person") };
    let gateway::Offered { bot: owner, thread, number, approval } = *offered;
    assert_eq!(owner.id, bot.id);
    let thread = thread.unwrap();
    assert_eq!((thread.channel_id.as_str(), thread.external_id.as_str(), thread.session_id.as_str()), ("telegram", "chat-1", lead.as_str()), "the prompt goes to the bot's conversation");
    let number = number.unwrap();
    assert_eq!(approval, gateway::PendingApproval { number, request_id: live.clone(), text: "Allow pandacode_design_write?".into(), design_approval_required: true, session_id: worker.clone() });
    let prompt = gateway::approval_prompt(number, &approval.text, true);
    assert!(prompt.starts_with(&format!("Approval #{number} needed: Allow pandacode_design_write?")) && prompt.contains(&format!("yes #{number} or no #{number}")), "{prompt}");
    // The channel's reply needs the number, and the request waits in the lead's list.
    assert_eq!(gateway::parse_command("yes", true), gateway::Command::ApprovalNumberRequired);
    let gateway::Command::Approve(answered, true, false) = gateway::parse_command(&format!("yes #{number}"), true) else { panic!("numbered reply") };
    assert_eq!(answered, number);

    let claimed = claim(&state, &bot, &lead, number, true).unwrap();
    assert_eq!(claimed.session_id, worker, "the answer goes to the worker's request");
    assert_eq!(claimed.request_id, live);
    run.answer(&state, &claimed.request_id, true);
    assert!(matches!(run.rx.try_recv(), Ok(crate::providers::RunInput::Approval { request_id, approved: true }) if request_id == "7"), "the worker's harness gets the approval");
    assert!(!run.approvals.lock().unwrap().contains(&live));
    assert!(waiting(&lead).is_empty(), "answered requests leave the lead's list");
    assert_eq!(claim(&state, &bot, &lead, number, true).unwrap_err(), "That request was already handled.");
    let store = state.store.lock().unwrap();
    let asked = &activity(&store, &bot.id, None, 10).unwrap()[0];
    assert_eq!(asked.summary, "Asked: Allow pandacode_design_write?");
    assert_eq!(asked.detail["sessionId"], worker);
}

#[test]
fn a_guard_deny_rule_refuses_a_team_workers_request() {
    let f = fixture();
    let (bot, lead, worker, state, mut run) = worker_request(&f, "web");
    let live = run.waiting("3");
    guard::add_rule(&state.store.lock().unwrap(), &bot.id, "*design_write*", "deny").unwrap();

    assert_eq!(offered(&state, &worker, &lead, &live, "Allow pandacode_design_write?"), gateway::Routed::Answered { approved: false });
    assert!(waiting(&lead).is_empty(), "a refused request is never offered");
    assert_eq!(claim(&state, &bot, &lead, 1, true).unwrap_err(), "That request was already handled.");
    assert!(run.rx.try_recv().is_err(), "the refusal is sent by `answer`, on the worker's task, not from here");
    let decided = activity(&state.store.lock().unwrap(), &bot.id, None, 10).unwrap();
    assert_eq!(decided[0].summary, "Denied by rule: Allow pandacode_design_write?", "{decided:?}");
    assert_eq!(decided[0].detail["sessionId"], worker);
    assert!(decided.iter().all(|entry| !entry.summary.starts_with("Asked")), "a refused request is never asked");
}

#[test]
fn a_wrong_number_does_not_answer_a_team_workers_request() {
    let f = fixture();
    let (bot, lead, worker, state, mut run) = worker_request(&f, "telegram");
    let live = run.waiting("5");
    let gateway::Routed::Asked(offered) = offered(&state, &worker, &lead, &live, "Allow pandacode_design_write?") else { panic!("a Design write needs a person") };
    let number = offered.number.unwrap();

    for wrong in [number - 1, number + 1] {
        let gateway::Command::Approve(answered, true, false) = gateway::parse_command(&format!("yes #{wrong}"), true) else { panic!("numbered reply") };
        assert_eq!(claim(&state, &bot, &lead, answered, true).unwrap_err(), "That request was already handled.");
    }
    assert!(run.rx.try_recv().is_err(), "nothing reached the worker");
    assert!(run.approvals.lock().unwrap().contains(&live), "the worker still waits");
    assert_eq!(waiting(&lead), [number]);
    // The right number still answers it.
    let claimed = claim(&state, &bot, &lead, number, true).unwrap();
    run.answer(&state, &claimed.request_id, true);
    assert!(matches!(run.rx.try_recv(), Ok(crate::providers::RunInput::Approval { request_id, approved: true }) if request_id == "5"));
    assert!(waiting(&lead).is_empty());
}

#[test]
fn an_ordinary_bot_thread_request_is_still_routed_by_its_own_conversation() {
    let f = fixture();
    let (bot, lead, worker, state, _run) = worker_request(&f, "telegram");
    let gateway::Routed::Asked(offered) = ({
        let store = state.store.lock().unwrap();
        gateway::route_approval(&store, &lead, "run:9", "Run `ls`", false, false).unwrap()
    }) else { panic!("asks a person") };
    let gateway::Offered { bot: owner, thread, approval, .. } = *offered;
    assert_eq!(owner.id, bot.id);
    assert_eq!(thread.as_ref().unwrap().session_id, lead);
    assert_eq!(approval.session_id, lead, "the conversation's own request names itself");
    assert_ne!(approval.session_id, worker);
    let store = state.store.lock().unwrap();
    assert!(conversation_through_team(&store, "not-a-bot-task").unwrap().is_none());
    assert_eq!(owner_through_team(&store, &worker).unwrap().unwrap().id, bot.id, "a worker still resolves to its bot");
    assert_eq!(conversation_through_team(&store, &worker).unwrap().unwrap().thread.unwrap().session_id, lead);
}

/// Signs the way a webhook caller must: HMAC-SHA256 of `{timestamp}.{body}` with the
/// secret's own bytes, as lowercase hex behind `sha256=`. Reimplemented here so the
/// tests pin the scheme independently of the module under test.
fn webhook_signature(secret: &str, timestamp: &str, body: &str) -> String {
    format!("sha256={}", hmac_hex(secret, &format!("{timestamp}.{body}")))
}

/// The bare lowercase hex a `t=...,v1=...` header carries.
fn hmac_hex(secret: &str, message: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(message.as_bytes());
    mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// The app handle behind a `MockRuntime`, which the webhook routes accept.
type MockApp = tauri::App<tauri::test::MockRuntime>;

#[test]
fn webhook_signatures_check_the_mac_freshness_and_header_rules() {
    let secret = "4f3a9c1e7b2d5f08a6c4e09b1d3f5a7c9e2b4d6f8a0c2e4b6d8f0a2c4e6b8d0f";
    let now = 1_700_000_000;
    let body = r#"{"text":"deploy"}"#;
    let at = |delta: i64| (now + delta).to_string();
    let signed_at = |delta: i64| webhook_signature(secret, &at(delta), body);
    assert!(webhooks::verify(secret, &at(-100), body, Some(&signed_at(-100)), now), "a fresh valid signature verifies");
    assert!(!webhooks::verify(&"f".repeat(64), &at(-100), body, Some(&signed_at(-100)), now), "a signature made with another key is refused");
    assert!(!webhooks::verify(secret, &at(-100), r#"{"text":"other"}"#, Some(&signed_at(-100)), now), "a signature over another body is refused");
    assert!(!webhooks::verify(secret, &at(-100), &format!("{body} "), Some(&signed_at(-100)), now), "a tampered body is refused");
    assert!(!webhooks::verify(secret, &at(-301), body, Some(&signed_at(-301)), now), "a timestamp 301 seconds old is refused");
    assert!(webhooks::verify(secret, &at(-300), body, Some(&signed_at(-300)), now), "a timestamp exactly 300 seconds old is still accepted");
    assert!(!webhooks::verify(secret, &at(301), body, Some(&signed_at(301)), now), "a timestamp 301 seconds in the future is refused");
    assert!(webhooks::verify(secret, &at(300), body, Some(&signed_at(300)), now), "a timestamp exactly 300 seconds in the future is still accepted");
    assert!(!webhooks::verify(secret, &at(-100), body, None, now), "a missing signature header is refused");
    assert!(!webhooks::verify(secret, &at(-100), body, Some(&signed_at(-100)[7..]), now), "a header without the sha256= prefix is refused");
    assert!(!webhooks::verify(secret, &at(-100), body, Some("sha256=not-hex"), now), "a header whose hex is malformed is refused");
    assert!(!webhooks::verify(secret, &at(-100), body, Some("sha256="), now), "an empty signature is refused");
    let upper = format!("sha256={}", signed_at(-100)[7..].to_ascii_uppercase());
    assert!(!webhooks::verify(secret, &at(-100), body, Some(&upper), now), "signatures compare as lowercase hex only");
    for bad in ["not-a-number", "12x4", "1.5", ""] {
        assert!(!webhooks::verify(secret, bad, body, Some(&webhook_signature(secret, bad, body)), now), "a timestamp that is not a decimal integer is refused: {bad:?}");
    }
}

#[test]
fn webhook_events_prefer_json_text_and_fall_back_to_the_trimmed_body() {
    assert_eq!(webhooks::parse_event(r#"{"text":" deploy please "}"#).as_deref(), Some("deploy please"), "json text wins and is trimmed");
    assert_eq!(webhooks::parse_event("  not json  ").as_deref(), Some("not json"), "invalid json falls back to the trimmed body");
    assert_eq!(webhooks::parse_event(r#"{"text": 7}"#).as_deref(), Some(r#"{"text": 7}"#), "non-string text falls back to the trimmed body");
    assert_eq!(webhooks::parse_event(r#"{"other":"x"}"#).as_deref(), Some(r#"{"other":"x"}"#), "json without text falls back to the trimmed body");
    assert_eq!(webhooks::parse_event(""), None, "an empty body has no event");
    assert_eq!(webhooks::parse_event("   "), None, "a whitespace body has no event");
    assert_eq!(webhooks::parse_event(r#"{"text":"  "}"#), None, "whitespace-only text has no event");
}

#[test]
fn webhooks_round_trip_create_list_enable_and_delete() {
    let f = fixture();
    let scout = bot(&f);
    let writer = create(&f.store, &input("Writer"), &f.root).unwrap();
    assert!(webhooks::create(&f.store, "missing", "Hook", "Deploy the site").is_err(), "a webhook needs an existing bot");
    let first = webhooks::create(&f.store, &scout.id, "Deploy", "Deploy the site").unwrap();
    assert_eq!((first.bot_id.as_str(), first.title.as_str(), first.prompt.as_str()), (scout.id.as_str(), "Deploy", "Deploy the site"));
    assert_eq!((first.enabled, first.last_timestamp), (true, 0), "a fresh webhook is enabled with no accepted timestamp yet");
    assert!(!first.id.is_empty() && !first.created_at.is_empty());
    let second = webhooks::create(&f.store, &scout.id, "Second", "Summarize the log").unwrap();
    let third = webhooks::create(&f.store, &scout.id, "Third", "Check the inbox").unwrap();
    webhooks::create(&f.store, &writer.id, "Elsewhere", "Other bot's hook").unwrap();
    assert_eq!(webhooks::list(&f.store, &scout.id).unwrap().iter().map(|hook| hook.id.as_str()).collect::<Vec<_>>(), [first.id.as_str(), second.id.as_str(), third.id.as_str()], "list keeps created order");
    assert_eq!(webhooks::list(&f.store, &writer.id).unwrap().len(), 1, "lists are per bot");
    assert_eq!(webhooks::get(&f.store, &second.id).unwrap().title, "Second");
    assert_eq!(webhooks::get(&f.store, "missing"), None);
    webhooks::set_enabled(&f.store, &first.id, false).unwrap();
    assert!(!webhooks::get(&f.store, &first.id).unwrap().enabled);
    webhooks::set_enabled(&f.store, &first.id, true).unwrap();
    assert!(webhooks::get(&f.store, &first.id).unwrap().enabled);
    webhooks::delete(&f.store, &third.id).unwrap();
    assert_eq!(webhooks::list(&f.store, &scout.id).unwrap().len(), 2, "delete removes the row");
    assert_eq!(webhooks::get(&f.store, &third.id), None);
}

#[test]
fn a_bot_can_hold_at_most_50_webhooks_and_the_cap_is_per_bot() {
    let f = fixture();
    let scout = bot(&f);
    for n in 0..50 {
        webhooks::create(&f.store, &scout.id, &format!("Hook {n}"), "Deploy the site").unwrap();
    }
    let refused = webhooks::create(&f.store, &scout.id, "One too many", "Deploy the site").unwrap_err();
    assert!(refused.contains("50"), "the refusal names the cap: {refused}");
    let writer = create(&f.store, &input("Writer"), &f.root).unwrap();
    assert!(webhooks::create(&f.store, &writer.id, "Other bot", "Deploy the site").is_ok(), "the cap is per bot");
    assert_eq!(webhooks::list(&f.store, &scout.id).unwrap().len(), 50);
}

#[test]
fn webhook_secrets_rotate_leave_with_the_row_and_never_enter_rows_or_listings() {
    let f = fixture();
    let scout = bot(&f);
    let hook = webhooks::create(&f.store, &scout.id, "Deploy", "Deploy the site").unwrap();
    let first = super::secrets::get(&hook.id, "signing_secret").expect("creating a webhook stores a signing secret");
    assert_eq!(first.len(), 64);
    assert!(first.chars().all(|c| c.is_ascii_digit() || matches!(c, 'a'..='f')), "the secret is 64 lowercase hex characters");
    assert_eq!(webhooks::secret_key(&hook.id), format!("{}:signing_secret", hook.id));
    let rotated = webhooks::rotate_secret(&f.store, &hook.id).unwrap();
    assert_eq!(rotated.len(), 64);
    assert!(rotated.chars().all(|c| c.is_ascii_digit() || matches!(c, 'a'..='f')), "rotating returns 64 lowercase hex characters");
    assert_ne!(rotated, first, "rotating replaces the secret");
    assert_eq!(super::secrets::get(&hook.id, "signing_secret").as_deref(), Some(rotated.as_str()), "rotate stores the hex it returns");
    let listed = format!("{:?} {:?}", webhooks::list(&f.store, &scout.id), webhooks::get(&f.store, &hook.id));
    assert!(!listed.contains(&rotated) && !listed.contains(&first), "secrets never appear in list or get output");
    let row: String = f.store.db.query_row("SELECT id||bot_id||title||prompt FROM bot_webhooks WHERE id=?1", [&hook.id], |r| r.get(0)).unwrap();
    assert!(!row.contains(&rotated) && !row.contains(&first), "secrets never enter the database row");
    webhooks::delete(&f.store, &hook.id).unwrap();
    assert_eq!(super::secrets::get(&hook.id, "signing_secret"), None, "delete removes the signing secret");
}

#[test]
fn webhook_route_classifies_unknown_disabled_unsigned_stale_and_empty_requests() {
    let f = fixture();
    let scout = bot(&f);
    let app = tauri::test::mock_app();
    let hook = webhooks::create(&f.store, &scout.id, "Deploy hook", "Deploy the site").unwrap();
    let secret = webhooks::rotate_secret(&f.store, &hook.id).unwrap();
    let now = 1_700_000_000;
    let fresh = "1699999900"; // now - 100
    let body = r#"{"text":"deploy"}"#;
    let signed_fresh = webhook_signature(&secret, fresh, body);
    let route = |id: &str, timestamp: Option<&str>, signature: Option<&str>, request_body: &str| {
        webhooks::route(app.handle(), &f.store, id, timestamp, signature, request_body, now)
    };
    let error_of = |response: &http::Response| {
        assert_eq!(response.content_type, "application/json");
        let value: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
        value["error"].as_str().unwrap_or_default().to_owned()
    };
    assert_eq!(route("missing", Some(fresh), Some(&signed_fresh), body).status, 404, "an unknown webhook id is 404");
    assert!(!error_of(&route("missing", Some(fresh), Some(&signed_fresh), body)).is_empty(), "404 bodies are json with an error");
    webhooks::set_enabled(&f.store, &hook.id, false).unwrap();
    assert_eq!(route(&hook.id, Some(fresh), Some(&signed_fresh), body).status, 403, "a disabled webhook is 403 even with a valid signature");
    assert!(!error_of(&route(&hook.id, Some(fresh), Some(&signed_fresh), body)).is_empty());
    webhooks::set_enabled(&f.store, &hook.id, true).unwrap();
    assert_eq!(route(&hook.id, Some(fresh), Some("sha256=deadbeef"), body).status, 401, "a bad signature is 401");
    assert_eq!(route(&hook.id, Some(fresh), None, body).status, 401, "a missing signature is 401");
    let old = "1699999600"; // now - 400, validly signed but outside the freshness window
    assert_eq!(route(&hook.id, Some(old), Some(&webhook_signature(&secret, old, body)), body).status, 401, "a timestamp outside the window is 401");
    assert_eq!(route(&hook.id, Some("not-a-number"), Some(&webhook_signature(&secret, "not-a-number", body)), body).status, 401, "a malformed timestamp is 401");
    let empty = route(&hook.id, Some(fresh), Some(&webhook_signature(&secret, fresh, "   ")), "   ");
    assert_eq!(empty.status, 400, "a body with no text is 400");
    assert!(!error_of(&empty).is_empty());
}

/// A helper for the auth-method tests: a webhook on a bot, driven through `Auth`.
fn webhook_fixture() -> (Fixture, webhooks::Webhook, MockApp) {
    let f = fixture();
    let scout = bot(&f);
    let app = tauri::test::mock_app();
    let hook = webhooks::create(&f.store, &scout.id, "Hook", "Do the thing").unwrap();
    (f, hook, app)
}

fn post(app: &MockApp, store: &crate::storage::Store, id: &str, auth: webhooks::Auth<'_>) -> (u16, serde_json::Value) {
    let response = webhooks::route_with(app.handle(), store, id, &auth);
    (response.status, serde_json::from_slice(&response.body).unwrap_or_default())
}

#[test]
fn webhook_requires_a_method_so_a_url_alone_starts_nothing() {
    let (f, hook, _app) = webhook_fixture();
    let settings = |json: serde_json::Value| serde_json::from_value::<webhooks::WebhookSettings>(json).unwrap();
    let refused = webhooks::update(&f.store, &hook.id, &settings(serde_json::json!({"requireSignature": false}))).unwrap_err();
    assert_eq!(refused, webhooks::NEEDS_METHOD);
    assert!(webhooks::get(&f.store, &hook.id).unwrap().require_signature, "a refused update changes nothing");
    let with_ips = webhooks::update(&f.store, &hook.id, &settings(serde_json::json!({"requireSignature": false, "allowedIps": ["10.0.0.0/8"]}))).unwrap();
    assert!(!with_ips.require_signature && with_ips.allowed_ips == ["10.0.0.0/8"], "an allowlist is a method");
    let cleared = webhooks::update(&f.store, &hook.id, &settings(serde_json::json!({"allowedIps": [], "requireToken": false}))).unwrap_err();
    assert_eq!(cleared, webhooks::NEEDS_METHOD, "taking the last method away is refused");
    assert_eq!(webhooks::update(&f.store, &hook.id, &settings(serde_json::json!({"allowedIps": ["10.0.0.0/33"]}))).unwrap_err(), "10.0.0.0/33 is not a valid IP address or range.");
    // A junk entry is refused and the stored list is untouched.
    assert_eq!(webhooks::get(&f.store, &hook.id).unwrap().allowed_ips, ["10.0.0.0/8"]);
}

#[test]
fn webhook_accepts_the_token_header_forms_and_refuses_a_wrong_one() {
    let (f, hook, app) = webhook_fixture();
    webhooks::update(&f.store, &hook.id, &serde_json::from_value(serde_json::json!({"requireSignature": false, "requireToken": true})).unwrap()).unwrap();
    let token = webhooks::rotate_token(&f.store, &hook.id).unwrap();
    let body = r#"{"text":"deploy"}"#;
    let auth = |token: Option<String>| webhooks::Auth { token, loopback_host: true, body, now: 1_700_000_000, ..Default::default() };
    // Each accepted event is counted by the limiter, so give distinct bodies.
    for marker in ["a", "b", "c"] {
        let event: &'static str = Box::leak(format!("{{\"text\":\"{marker}\"}}").into_boxed_str());
        let auth = webhooks::Auth { token: Some(token.clone()), loopback_host: true, body: event, now: 1_700_000_000, ..Default::default() };
        let (status, _) = post(&app, &f.store, &hook.id, auth);
        assert!((200..300).contains(&status), "a correct token is accepted: {status}");
    }
    // All three header forms a service might send are read into that token.
    let one = |name: &str, value: &str| [(name.to_string(), value.to_string())].into_iter().collect::<std::collections::HashMap<_, _>>();
    let raw = token.clone();
    assert_eq!(webhooks::token_from(&one("authorization", &format!("Bearer {raw}"))), Some(raw.clone()), "Authorization: Bearer");
    assert_eq!(webhooks::token_from(&one("x-api-key", &raw)), Some(raw.clone()), "X-Api-Key");
    assert_eq!(webhooks::token_from(&one("x-pandacode-token", &raw)), Some(raw.clone()), "X-PandaCode-Token");
    assert_eq!(webhooks::token_from(&std::collections::HashMap::new()), None, "no header, no token");
    let (status, body_json) = post(&app, &f.store, &hook.id, auth(Some("wrong".into())));
    assert_eq!((status, body_json["error"].as_str().unwrap()), (401, "Invalid or missing API token."), "a wrong token is refused");
    assert_eq!(post(&app, &f.store, &hook.id, auth(None)).0, 401, "a missing token is refused");
}

#[test]
fn webhook_signature_accepts_both_wire_formats() {
    let (f, hook, app) = webhook_fixture();
    let secret = webhooks::rotate_secret(&f.store, &hook.id).unwrap();
    let body = r#"{"text":"deploy"}"#;
    let now = 1_700_000_000;
    let (legacy, stripe) = ("1699999900", "1699999901");
    let signed = webhook_signature(&secret, legacy, body);
    let stripe_header = format!("t={stripe},v1={}", hmac_hex(&secret, &format!("{stripe}.{body}")));
    let send = |timestamp: Option<&'static str>, header: Option<&str>| webhooks::route(app.handle(), &f.store, &hook.id, timestamp, header, body, now).status;
    assert!((200..300).contains(&send(Some(legacy), Some(&signed))), "the legacy pair is accepted");
    assert!((200..300).contains(&send(None, Some(&stripe_header))), "the single t=,v1= header is accepted");
    assert_eq!(send(None, Some(&format!("t={stripe},v1=deadbeef"))), 401, "a tampered digest is refused");
    assert_eq!(send(None, Some(&format!("t={stripe}"))), 401, "a header with no digest is refused");
    let stale = "1699999000";
    assert_eq!(send(None, Some(&format!("t={stale},v1={}", hmac_hex(&secret, &format!("{stale}.{body}"))))), 401, "a stale t= header is refused");
}

#[test]
fn webhook_ip_allowlist_uses_the_peer_unless_forwarding_is_trusted() {
    let (f, hook, app) = webhook_fixture();
    webhooks::update(&f.store, &hook.id, &serde_json::from_value(serde_json::json!({"requireSignature": false, "allowedIps": ["10.0.0.0/8"]})).unwrap()).unwrap();
    let body = r#"{"text":"deploy"}"#;
    let reach = |peer: &str, forwarded: Option<&'static str>| {
        let auth = webhooks::Auth { peer: Some(peer.parse().unwrap()), forwarded_for: forwarded, loopback_host: true, body, now: 1_700_000_000, ..Default::default() };
        post(&app, &f.store, &hook.id, auth).0
    };
    assert!((200..300).contains(&reach("10.1.2.3", None)), "an address inside the range is allowed");
    assert_eq!(reach("11.1.2.3", None), 403, "an address outside the range is refused");
    assert_eq!(reach("11.1.2.3", Some("10.1.2.3")), 403, "a forwarded address is ignored unless trusted");
    let mut trust = webhooks::get(&f.store, &hook.id).unwrap();
    trust.trust_forwarded = true;
    webhooks::update(&f.store, &hook.id, &serde_json::from_value(serde_json::json!({"trustForwarded": true})).unwrap()).unwrap();
    assert!((200..300).contains(&reach("11.1.2.3", Some("10.1.2.3"))), "a trusted forwarded address is judged instead of the peer");
    assert_eq!(reach("11.1.2.3", Some("10.1.2.3, 172.16.0.1")), 202, "the left-most forwarded address is the caller");
}

#[test]
fn webhook_public_host_is_refused_unless_the_owner_allows_it() {
    let (f, hook, app) = webhook_fixture();
    let body = r#"{"text":"deploy"}"#;
    let send = |loopback: bool| {
        let auth = webhooks::Auth { loopback_host: loopback, body, now: 1_700_000_000, peer: Some("127.0.0.1".parse().unwrap()), ..Default::default() };
        let response = webhooks::route_with(app.handle(), &f.store, &hook.id, &auth);
        response.status
    };
    assert_eq!(send(false), 403, "a non-loopback Host is refused by default");
    webhooks::update(&f.store, &hook.id, &serde_json::from_value(serde_json::json!({"allowPublicHost": true, "requireSignature": false, "allowedIps": ["0.0.0.0/0", "::/0"]})).unwrap()).unwrap();
    assert!((200..300).contains(&send(false)), "a public Host is accepted once allowed");
}

#[test]
fn webhook_duplicate_delivery_ids_start_nothing() {
    let (f, hook, app) = webhook_fixture();
    let secret = webhooks::rotate_secret(&f.store, &hook.id).unwrap();
    let body = r#"{"text":"deploy"}"#;
    let now = 1_700_000_000;
    let send = |timestamp: &'static str, delivery: &'static str| {
        let auth = webhooks::Auth {
            timestamp: Some(timestamp),
            signature: Some(Box::leak(webhook_signature(&secret, timestamp, body).into_boxed_str())),
            delivery: Some(delivery),
            loopback_host: true,
            body,
            now,
            ..Default::default()
        };
        post(&app, &f.store, &hook.id, auth)
    };
    assert_eq!(send("1699999900", "d-1").0, 202, "the first delivery is accepted");
    let (status, json) = send("1699999901", "d-1");
    assert_eq!((status, json["duplicate"].as_bool()), (200, Some(true)), "a repeat of the same id reports a duplicate");
    assert_eq!(webhooks::get(&f.store, &hook.id).unwrap().last_delivery.as_deref(), Some("d-1"));
    assert_eq!(send("1699999902", "d-2").0, 202, "a new delivery id is accepted");
}

#[test]
fn accepted_webhooks_record_their_timestamp_and_replays_are_refused() {
    let f = fixture();
    let scout = bot(&f);
    let app = tauri::test::mock_app();
    let hook = webhooks::create(&f.store, &scout.id, "Deploy hook", "Deploy the site").unwrap();
    let secret = webhooks::rotate_secret(&f.store, &hook.id).unwrap();
    let now = 1_700_000_000;
    let body = r#"{"text":"deploy"}"#;
    let send = |timestamp: &str| webhooks::route(app.handle(), &f.store, &hook.id, Some(timestamp), Some(&webhook_signature(&secret, timestamp, body)), body, now);
    let first = send("1699999900");
    assert_eq!(first.status, 202, "a valid signed request is accepted");
    assert_eq!(first.content_type, "application/json");
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&first.body).unwrap()["ok"], true, "the accepted body is json ok:true");
    assert_eq!(webhooks::get(&f.store, &hook.id).unwrap().last_timestamp, 1_699_999_900, "last_timestamp becomes the accepted timestamp, not now");
    assert_eq!(send("1699999900").status, 401, "the same timestamp cannot be replayed, even with a valid signature");
    assert_eq!(send("1699999800").status, 401, "an older timestamp cannot be replayed");
    assert_eq!(webhooks::get(&f.store, &hook.id).unwrap().last_timestamp, 1_699_999_900, "refused requests never move last_timestamp");
    assert_eq!(send("1700000000").status, 202, "a newer fresh timestamp is accepted");
    assert_eq!(webhooks::get(&f.store, &hook.id).unwrap().last_timestamp, 1_700_000_000);
}

#[test]
fn bots_upgrade_creates_the_webhook_table_without_an_app_schema_bump() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE bots(id TEXT PRIMARY KEY, name TEXT NOT NULL);").unwrap();
    upgrade(&db).unwrap();
    upgrade(&db).unwrap();
    let count = |sql: &str| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='bot_webhooks'"), 1, "upgrade creates bot_webhooks");
    assert!(count("SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='bot_webhooks'") >= 1, "the bot_id index rides the same schema");
    let mut columns: Vec<String> = Vec::new();
    let mut statement = db.prepare("SELECT name FROM pragma_table_info('bot_webhooks')").unwrap();
    let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
    for row in rows {
        columns.push(row.unwrap());
    }
    columns.sort();
    for expected in [
        "id", "bot_id", "title", "prompt", "enabled", "last_timestamp", "created_at",
        "require_signature", "require_token", "allowed_ips", "trust_forwarded", "allow_public_host", "last_delivery",
    ] {
        assert!(columns.iter().any(|name| name == expected), "bot_webhooks has {expected}: {columns:?}");
    }
    assert_eq!(crate::storage::SCHEMA_VERSION, 37, "bot_webhooks rides bots::SCHEMA and never bumps the app schema");
}
