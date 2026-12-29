use super::*;
use std::sync::{atomic::AtomicU8, Mutex};

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    store: Store,
    root: TempDir,
}

fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!("pandacode-bot-sched-{}", crate::storage::id()));
    std::fs::create_dir_all(&root).unwrap();
    Fixture { store: Store::open(std::path::Path::new(":memory:")).unwrap(), root: TempDir(root) }
}

#[test]
fn console_refusal_is_deferred_without_looking_up_the_bot_thread() {
    assert!(is_deferred_error(crate::CONSOLE_RUNNING_ERROR));
    assert!(!is_deferred_error(crate::ALREADY_RUNNING_ERROR));
    assert!(is_deferred_error(crate::SHUTDOWN_ERROR));
}

fn bot_input(name: &str, heartbeat_minutes: i64) -> super::super::BotInput {
    super::super::BotInput {
        name: name.into(),
        role: "Assistant".into(),
        instructions: "Be brief.".into(),
        provider: "claude".into(),
        model: "default".into(),
        mode: "ask".into(),
        heartbeat_minutes,
        ..Default::default()
    }
}

#[test]
fn next_due_at_returns_none_when_unarmed_and_earliest_when_armed() {
    let f = fixture();
    assert_eq!(next_due_at(&f.store), Ok(None), "no bots or schedules armed");

    let quiet = super::super::create(&f.store, &bot_input("Quiet", 0), &f.root.0).unwrap();
    assert_eq!(next_due_at(&f.store), Ok(None), "bot without heartbeat or schedules leaves scheduler idle");

    let now = 1_767_225_600_000;
    let sched = create(
        &f.store,
        &quiet.id,
        &ScheduleInput {
            title: "Morning".into(),
            prompt: "Check inbox".into(),
            kind: "once".into(),
            run_at: Some(now + 20 * MINUTE),
            ..Default::default()
        },
        "user",
        now,
    )
    .unwrap();
    assert_eq!(next_due_at(&f.store), Ok(Some(now + 20 * MINUTE)));

    set_enabled(&f.store, &quiet.id, &sched.id, false, now).unwrap();
    assert_eq!(next_due_at(&f.store), Ok(None), "disabled schedule does not arm scheduler");

    set_enabled(&f.store, &quiet.id, &sched.id, true, now).unwrap();
    super::super::set_paused(&f.store, &quiet.id, true).unwrap();
    assert_eq!(next_due_at(&f.store), Ok(None), "paused bot schedules do not arm scheduler");

    super::super::set_paused(&f.store, &quiet.id, false).unwrap();
    assert_eq!(next_due_at(&f.store), Ok(Some(now + 20 * MINUTE)));

    // Add a second bot with an earlier heartbeat; earliest timestamp wins.
    let watcher = super::super::create(&f.store, &bot_input("Watcher", 10), &f.root.0).unwrap();
    f.store
        .db
        .execute("UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1", params![watcher.id, now + 5 * MINUTE])
        .unwrap();
    assert_eq!(next_due_at(&f.store), Ok(Some(now + 5 * MINUTE)));

    // Pausing the heartbeat bot falls back to the active schedule.
    super::super::set_paused(&f.store, &watcher.id, true).unwrap();
    assert_eq!(next_due_at(&f.store), Ok(Some(now + 20 * MINUTE)));
}

#[tokio::test]
async fn run_tick_emits_only_when_due_work_fires() {
    let f = fixture();
    let bot = super::super::create(&f.store, &bot_input("Scout", 0), &f.root.0).unwrap();
    let now = 1_767_225_600_000;
    create(
        &f.store,
        &bot.id,
        &ScheduleInput {
            title: "Later".into(),
            prompt: "Run check".into(),
            kind: "once".into(),
            run_at: Some(now + 10 * MINUTE),
            ..Default::default()
        },
        "user",
        now,
    )
    .unwrap();

    let store = Mutex::new(f.store);
    let shutdown = AtomicU8::new(0);
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let mut emitted = 0usize;
    let mut ran_schedules = 0usize;
    let mut ran_heartbeats = 0usize;

    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        now + MINUTE,
        |_| {
            ran_schedules += 1;
            std::future::ready(RunOutcome::Settled)
        },
        |_| {
            ran_heartbeats += 1;
            std::future::ready(RunOutcome::Settled)
        },
        || emitted += 1,
    )
    .await;
    assert!(!fired);
    assert_eq!((emitted, ran_schedules, ran_heartbeats), (0, 0, 0), "nothing due must not emit bots-changed");

    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        now + 10 * MINUTE,
        |_| {
            ran_schedules += 1;
            std::future::ready(RunOutcome::Settled)
        },
        |_| {
            ran_heartbeats += 1;
            std::future::ready(RunOutcome::Settled)
        },
        || emitted += 1,
    )
    .await;
    assert!(fired);
    assert_eq!((emitted, ran_schedules, ran_heartbeats), (1, 1, 0), "due schedule fires and emits once");

    // Second tick after one-off schedule was advanced: nothing left due, no emit.
    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        now + 11 * MINUTE,
        |_| {
            ran_schedules += 1;
            std::future::ready(RunOutcome::Settled)
        },
        |_| {
            ran_heartbeats += 1;
            std::future::ready(RunOutcome::Settled)
        },
        || emitted += 1,
    )
    .await;
    assert!(!fired);
    assert_eq!(emitted, 1);

    // Idle run_loop stays pending with 0 wakeups until notified and stops on shutdown.
    let wake = tokio::sync::Notify::new();
    let loop_emits = std::cell::Cell::new(0usize);
    let scheduler = run_loop(
        &store,
        &shutdown,
        &claim_cleanup,
        &wake,
        |_| std::future::ready(RunOutcome::Settled),
        |_| std::future::ready(RunOutcome::Settled),
        || loop_emits.set(loop_emits.get() + 1),
    );
    tokio::pin!(scheduler);
    assert!(futures_util::poll!(scheduler.as_mut()).is_pending());
    assert_eq!(loop_emits.get(), 0);
    shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
    wake.notify_one();
    assert!(futures_util::poll!(scheduler).is_ready());
    assert_eq!(loop_emits.get(), 0);
}

#[tokio::test]
async fn run_tick_does_not_consume_or_deliver_due_work_during_shutdown() {
    let f = fixture();
    let now = 1_767_225_600_000;
    let due_at = now + MINUTE;
    let bot = super::super::create(&f.store, &bot_input("Scout", 10), &f.root.0).unwrap();
    f.store
        .db
        .execute("UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1", params![bot.id, due_at])
        .unwrap();
    let one_shot = create(
        &f.store,
        &bot.id,
        &ScheduleInput {
            title: "Once".into(),
            prompt: "Send digest".into(),
            kind: "once".into(),
            run_at: Some(due_at),
            ..Default::default()
        },
        "user",
        now,
    )
    .unwrap();

    let store = Mutex::new(f.store);
    let shutdown = AtomicU8::new(1);
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let mut emitted = 0usize;
    let mut ran_schedules = 0usize;
    let mut ran_heartbeats = 0usize;

    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        due_at,
        |_| {
            ran_schedules += 1;
            std::future::ready(RunOutcome::Settled)
        },
        |_| {
            ran_heartbeats += 1;
            std::future::ready(RunOutcome::Settled)
        },
        || emitted += 1,
    )
    .await;
    assert!(!fired);
    assert_eq!((emitted, ran_schedules, ran_heartbeats), (0, 0, 0), "shutdown must prevent delivery");
    {
        let guard = store.lock().unwrap();
        let kept = get(&guard, &one_shot.id).unwrap();
        assert_eq!(
            (kept.enabled, kept.next_run_at, kept.last_run_at),
            (true, Some(due_at), None),
            "due one-off bot schedule must remain unconsumed during shutdown"
        );
        let kept_bot = super::super::get(&guard, &bot.id).unwrap();
        assert_eq!(kept_bot.next_heartbeat_at, Some(due_at), "due heartbeat must remain unconsumed during shutdown");
    }

    // Shutdown racing mid-tick stops subsequent schedule/heartbeat deliveries.
    shutdown.store(0, std::sync::atomic::Ordering::SeqCst);
    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        due_at,
        |_| {
            ran_schedules += 1;
            shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(RunOutcome::Settled)
        },
        |_| {
            ran_heartbeats += 1;
            std::future::ready(RunOutcome::Settled)
        },
        || emitted += 1,
    )
    .await;
    assert!(fired);
    assert_eq!(ran_schedules, 1, "first schedule started before shutdown");
    assert_eq!(ran_heartbeats, 0, "shutdown mid-tick must stop subsequent heartbeat delivery");
    let guard = store.lock().unwrap();
    let kept_bot = super::super::get(&guard, &bot.id).unwrap();
    assert_eq!(kept_bot.next_heartbeat_at, Some(due_at), "the skipped heartbeat must stay due");
    assert_eq!(emitted, 1, "the claimed schedule must emit bots-changed");
}

#[tokio::test]
async fn install_defers_both_one_shot_and_heartbeat_exactly_once() {
    let f = fixture();
    let now = 1_767_225_600_000;
    let due = now + MINUTE;
    let bot = super::super::create(&f.store, &bot_input("Scout", 10), &f.root.0).unwrap();
    f.store.db.execute("UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1", params![bot.id, due]).unwrap();
    create(&f.store, &bot.id, &ScheduleInput {
        title: "Once".into(), prompt: "Send digest".into(), kind: "once".into(),
        run_at: Some(due), ..Default::default()
    }, "user", now).unwrap();
    let store = Mutex::new(f.store);
    let mut runs = Vec::new();
    let mut beats = Vec::new();
    for tick in due..=due + 2 {
        let outcome = || std::future::ready(if tick == due && is_deferred_error(crate::APP_INSTALL_ERROR) {
            RunOutcome::Deferred
        } else {
            RunOutcome::Settled
        });
        run_tick(&store, &AtomicU8::new(0), &crate::schedules::ClaimCleanup::new(), tick,
            |_| { runs.push(tick); outcome() },
            |_| { beats.push(tick); outcome() },
            || {}).await;
    }
    assert_eq!(runs, [due, due + 1]);
    assert_eq!(beats, runs);
}

#[tokio::test]
async fn shutdown_between_claim_and_admission_restores_bot_schedule_and_heartbeat() {
    let f = fixture();
    let now = 1_767_225_600_000;
    let due_at = now + MINUTE;
    let bot = super::super::create(&f.store, &bot_input("Scout", 10), &f.root.0).unwrap();
    f.store
        .db
        .execute("UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1", params![bot.id, due_at])
        .unwrap();
    let one_shot = create(
        &f.store,
        &bot.id,
        &ScheduleInput {
            title: "Once".into(),
            prompt: "Send digest".into(),
            kind: "once".into(),
            run_at: Some(due_at),
            ..Default::default()
        },
        "user",
        now,
    )
    .unwrap();

    let store = Mutex::new(f.store);
    let shutdown = AtomicU8::new(0);
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let mut emitted = 0usize;

    // Case 1: shutdown starts after the one-shot bot schedule was claimed, before admission.
    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        due_at,
        |schedule| {
            // Verify the row was claimed before admission.
            {
                let guard = store.lock().unwrap();
                let mid = get(&guard, &schedule.id).unwrap();
                assert_eq!((mid.enabled, mid.next_run_at, mid.last_run_at), (false, None, Some(due_at)));
            }
            shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(RunOutcome::Deferred)
        },
        |_| -> std::future::Ready<RunOutcome> { panic!("shutdown must stop before heartbeat") },
        || emitted += 1,
    )
    .await;
    assert!(!fired);
    assert_eq!(emitted, 0);
    {
        let guard = store.lock().unwrap();
        let restored = get(&guard, &one_shot.id).unwrap();
        assert_eq!(
            (restored.enabled, restored.next_run_at, restored.last_run_at),
            (true, Some(due_at), None),
            "unstarted one-shot bot schedule must be restored enabled and due"
        );
        let kept_bot = super::super::get(&guard, &bot.id).unwrap();
        assert_eq!(kept_bot.next_heartbeat_at, Some(due_at));
    }

    // Case 2: schedule settles, then shutdown starts after the heartbeat was claimed, before admission.
    shutdown.store(0, std::sync::atomic::Ordering::SeqCst);
    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        due_at,
        |_| std::future::ready(RunOutcome::Settled),
        |claimed_bot| {
            {
                let guard = store.lock().unwrap();
                let mid = super::super::get(&guard, &claimed_bot.id).unwrap();
                assert_eq!(mid.next_heartbeat_at, heartbeat_after(10, due_at));
            }
            shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(RunOutcome::Deferred)
        },
        || emitted += 1,
    )
    .await;
    assert!(fired, "schedule settled");
    assert_eq!(emitted, 1);
    let guard = store.lock().unwrap();
    let restored_bot = super::super::get(&guard, &bot.id).unwrap();
    assert_eq!(
        restored_bot.next_heartbeat_at,
        Some(due_at),
        "unstarted heartbeat rejected by shutdown must be restored due"
    );
}

#[tokio::test]
async fn repeated_console_deferrals_keep_the_owed_occurrence_and_stay_quiet() {
    let f = fixture();
    let now = 1_767_225_600_000;
    let bot = super::super::create(&f.store, &bot_input("Scout", 0), &f.root.0).unwrap();
    let schedule = create(
        &f.store,
        &bot.id,
        &ScheduleInput { title: "Digest".into(), prompt: "Send digest".into(), kind: "interval".into(), interval_minutes: Some(30), ..Default::default() },
        "user",
        now,
    )
    .unwrap();
    let owed = schedule.next_run_at.unwrap();
    let store = Mutex::new(f.store);
    let shutdown = AtomicU8::new(0);
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let mut emitted = 0usize;
    let mut attempts = 0usize;
    for retry in 0..3 {
        let at = owed + retry * RETRY_WAIT.as_millis() as i64;
        let fired = run_tick(
            &store,
            &shutdown,
            &claim_cleanup,
            at,
            |_| {
                attempts += 1;
                std::future::ready(if is_deferred_error(crate::CONSOLE_RUNNING_ERROR) { RunOutcome::Deferred } else { RunOutcome::Settled })
            },
            |_| -> std::future::Ready<RunOutcome> { panic!("no heartbeat is armed") },
            || emitted += 1,
        )
        .await;
        assert!(!fired);
        let kept = get(&store.lock().unwrap(), &schedule.id).unwrap();
        assert_eq!((kept.enabled, kept.next_run_at, kept.last_run_at), (true, Some(owed), None), "retry {retry} keeps the occurrence owed");
    }
    assert_eq!((attempts, emitted), (3, 0));
    let after_console = owed + 5 * MINUTE;
    assert!(run_tick(&store, &shutdown, &claim_cleanup, after_console, |_| std::future::ready(RunOutcome::Settled), |_| std::future::ready(RunOutcome::Settled), || emitted += 1).await);
    let ran = get(&store.lock().unwrap(), &schedule.id).unwrap();
    assert_eq!((ran.last_run_at, ran.next_run_at, emitted), (Some(after_console), Some(after_console + 30 * MINUTE), 1), "the owed run fires once the console closes");
}

#[tokio::test]
async fn run_tick_skips_a_schedule_that_cannot_be_advanced() {
    let f = fixture();
    let now = 1_767_225_600_000;
    let due_at = now + MINUTE;
    let bot = super::super::create(&f.store, &bot_input("Scout", 0), &f.root.0).unwrap();
    let one_shot = create(
        &f.store,
        &bot.id,
        &ScheduleInput {
            title: "Once".into(),
            prompt: "Check inbox".into(),
            kind: "once".into(),
            run_at: Some(due_at),
            ..Default::default()
        },
        "user",
        now,
    )
    .unwrap();
    f.store.db.execute_batch(
        "CREATE TRIGGER reject_bot_schedule_update BEFORE UPDATE ON bot_schedules
         BEGIN SELECT RAISE(ABORT, 'schedule advance failed'); END;",
    ).unwrap();
    let store = Mutex::new(f.store);
    let shutdown = AtomicU8::new(0);
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let fired = run_tick(
        &store,
        &shutdown,
        &claim_cleanup,
        due_at,
        |_| -> std::future::Ready<RunOutcome> { panic!("an unclaimed schedule must not run") },
        |_| -> std::future::Ready<RunOutcome> { panic!("no heartbeat is due") },
        || panic!("no work was claimed"),
    ).await;
    assert!(!fired);
    let guard = store.lock().unwrap();
    let kept = get(&guard, &one_shot.id).unwrap();
    assert_eq!((kept.enabled, kept.next_run_at, kept.last_run_at), (true, Some(due_at), None));
}

#[test]
fn every_arming_write_wakes_the_scheduler_before_anything_that_can_fail() {
    fn body<'a>(source: &'a str, signature: &str) -> &'a str {
        let start = &source[source.find(signature).unwrap_or_else(|| panic!("{signature}"))..];
        &start[..start.find("\n}\n").unwrap()]
    }
    let schedules = include_str!("schedule.rs");
    let bots = include_str!("../bots.rs");
    for (source, signature, write) in [
        (schedules, "pub(crate) fn create(", "INSERT INTO bot_schedules"),
        (schedules, "pub(crate) fn set_enabled(", "UPDATE bot_schedules SET enabled"),
        (schedules, "pub(crate) fn delete(", "DELETE FROM bot_schedules"),
        (bots, "pub(crate) fn create(", "INSERT INTO bots("),
        (bots, "pub(crate) fn update(", "UPDATE bots SET name"),
        (bots, "pub(crate) fn set_paused(", "UPDATE bots SET paused"),
        (bots, "pub(crate) fn reset(", "transaction.commit()"),
        (bots, "pub(crate) fn delete(", "})?;"),
    ] {
        let body = body(source, signature);
        let written = body.find(write).unwrap_or_else(|| panic!("{signature} {write}"));
        let woken = written + body[written..].find("notify();").unwrap_or_else(|| panic!("{signature} never wakes"));
        let between = &body[written..woken];
        assert_eq!(between.matches("?;").count(), 1, "{signature}: only the write's own `?` precedes the wake");
    }
}

#[test]
fn tick_wait_backs_off_for_overdue_rows_and_caps_future_waits() {
    let now = 1_767_225_600_000;
    assert_eq!(tick_wait(None, now), None, "unarmed scheduler waits without a deadline");
    assert_eq!(tick_wait(Some(now), now), Some(RETRY_WAIT), "due-now row backs off instead of 0 ms spin");
    assert_eq!(tick_wait(Some(now - 1), now), Some(RETRY_WAIT), "overdue row backs off instead of 0 ms spin");
    assert_eq!(tick_wait(Some(now - 5 * MINUTE), now), Some(RETRY_WAIT));
    assert_ne!(tick_wait(Some(now), now), Some(std::time::Duration::ZERO));
    assert_eq!(tick_wait(Some(now + 2_000), now), Some(std::time::Duration::from_secs(2)));
    assert_eq!(tick_wait(Some(now + 120_000), now), Some(std::time::Duration::from_secs(120).min(MAX_WAIT)));
    assert_eq!(tick_wait(Some(now + 10 * MINUTE), now), Some(MAX_WAIT));
    // Only macOS reports a wake (`power::on_wake`); elsewhere the old 30 s tick bounds suspend lateness.
    let cap = if cfg!(target_os = "macos") { 300 } else { 30 };
    assert_eq!(MAX_WAIT, std::time::Duration::from_secs(cap));
    assert_eq!(
        wait_for_next(Err("database is locked".into()), now),
        Some(RETRY_WAIT),
        "transient DB error must back off by RETRY_WAIT instead of sleeping forever"
    );
}

#[tokio::test(start_paused = true)]
async fn run_loop_backs_off_by_retry_wait_on_next_due_at_error() {
    let f = fixture();
    let now = crate::storage::now();
    let bot = super::super::create(&f.store, &bot_input("Scout", 0), &f.root.0).unwrap();
    create(
        &f.store,
        &bot.id,
        &ScheduleInput {
            title: "Retry".into(),
            prompt: "Check after transient error".into(),
            kind: "once".into(),
            run_at: Some(now - 1_000),
            ..Default::default()
        },
        "user",
        now,
    )
    .unwrap();

    // Hide the table so both due and next_due_at observe a SQLite error.
    f.store.db.execute_batch("ALTER TABLE bot_schedules RENAME TO bot_schedules_hidden;").unwrap();
    assert!(next_due_at(&f.store).is_err());

    let store = Mutex::new(f.store);
    let shutdown = AtomicU8::new(0);
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let wake = tokio::sync::Notify::new();
    let ran_schedules = std::cell::Cell::new(0usize);
    let scheduler = run_loop(
        &store,
        &shutdown,
        &claim_cleanup,
        &wake,
        |_| {
            ran_schedules.set(ran_schedules.get() + 1);
            std::future::ready(RunOutcome::Settled)
        },
        |_| std::future::ready(RunOutcome::Settled),
        || {},
    );
    tokio::pin!(scheduler);
    assert!(futures_util::poll!(scheduler.as_mut()).is_pending());
    assert_eq!(ran_schedules.get(), 0);

    // Restore the table without notifying wake; the RETRY_WAIT timer alone must retry and fire.
    store
        .lock()
        .unwrap()
        .db
        .execute_batch("ALTER TABLE bot_schedules_hidden RENAME TO bot_schedules;")
        .unwrap();
    tokio::time::advance(RETRY_WAIT - std::time::Duration::from_secs(1)).await;
    assert!(futures_util::poll!(scheduler.as_mut()).is_pending());
    assert_eq!(ran_schedules.get(), 0, "must wait the full RETRY_WAIT backoff");

    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    assert!(futures_util::poll!(scheduler.as_mut()).is_pending());
    assert_eq!(ran_schedules.get(), 1, "loop must wake after RETRY_WAIT and fire the due schedule");

    shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
    wake.notify_one();
    assert!(futures_util::poll!(scheduler).is_ready());
}

#[tokio::test]
async fn quit_between_claim_and_admission_waits_for_bot_one_shot_restoration() {
    let _serial = crate::schedules::GLOBAL_CLAIM_CLEANUP_TEST_LOCK.lock().await;
    let _updates = crate::app_updates::test_install_lock();
    let (state, _project) = crate::concurrent_task_tests::test_state();
    let root = TempDir(std::env::temp_dir().join(format!("pandacode-bot-claim-barrier-{}", crate::storage::id())));
    std::fs::create_dir_all(&root.0).unwrap();
    let now = 1_767_225_600_000;
    let due_at = now + MINUTE;
    let (bot, session_id, one_shot) = {
        let store = state.store.lock().unwrap();
        let bot = super::super::create(&store, &bot_input("Scout", 10), &root.0).unwrap();
        store
            .db
            .execute("UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1", params![bot.id, due_at])
            .unwrap();
        let (session_id, _) = super::super::thread_session(&store, &bot, "schedule", "schedule", "Scout · Scheduled work").unwrap();
        let one_shot = create(
            &store,
            &bot.id,
            &ScheduleInput {
                title: "Once".into(),
                prompt: "Send digest".into(),
                kind: "once".into(),
                run_at: Some(due_at),
                ..Default::default()
            },
            "user",
            now,
        )
        .unwrap();
        (bot, session_id, one_shot)
    };

    let resume_delivery = tokio::sync::Notify::new();
    let emitted = std::cell::Cell::new(0usize);
    let tick = run_tick(
        &state.store,
        &state.shutdown,
        crate::schedules::claim_cleanup(),
        due_at,
        |schedule| {
            // Confirm the one-shot was already advanced in SQLite and mirror `gateway::run_scheduled`'s
            // `'scheduled'` activity insert before agent admission.
            let entry = {
                let store = state.store.lock().unwrap();
                let mid = get(&store, &schedule.id).unwrap();
                assert_eq!((mid.enabled, mid.next_run_at, mid.last_run_at), (false, None, Some(due_at)));
                super::super::log_entry(&store, &schedule.bot_id, "scheduled", "Scheduled: Once", json!({"sessionId": session_id})).unwrap()
            };
            let state = &state;
            let session_id = &session_id;
            let resume_delivery = &resume_delivery;
            async move {
                resume_delivery.notified().await;
                let agents = crate::run_requests::lock_agents(&state.agents).unwrap();
                let err = crate::check_run_available(state, &agents, session_id).unwrap_err();
                drop(agents);
                assert_eq!(err, crate::SHUTDOWN_ERROR);
                assert!(is_deferred_error(&err));
                let store = state.store.lock().unwrap();
                super::super::unlog(&store, &schedule.bot_id, entry).unwrap();
                RunOutcome::Deferred
            }
        },
        |_| -> std::future::Ready<RunOutcome> { panic!("shutdown must stop before heartbeat") },
        || emitted.set(emitted.get() + 1),
    );
    tokio::pin!(tick);
    assert!(futures_util::poll!(tick.as_mut()).is_pending());

    // Quit starts with no registered agents while the bot claim is still in flight.
    assert!(crate::run_requests::lock_agents(&state.agents).unwrap().is_empty());
    state.shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
    let cleanup = crate::schedules::wait_for_claim_cleanup(tokio::time::Instant::now() + std::time::Duration::from_secs(1));
    tokio::pin!(cleanup);
    assert!(futures_util::poll!(cleanup.as_mut()).is_pending(), "quit barrier must wait for in-flight bot claim cleanup");

    resume_delivery.notify_one();
    let fired = tick.await;
    assert!(!fired);
    assert_eq!(emitted.get(), 0);
    assert!(futures_util::poll!(cleanup).is_ready(), "quit barrier must release once bot claim cleanup finishes");

    {
        let store = state.store.lock().unwrap();
        let restored = get(&store, &one_shot.id).unwrap();
        assert_eq!(
            (restored.enabled, restored.next_run_at, restored.last_run_at),
            (true, Some(due_at), None),
            "unstarted one-shot bot schedule must be restored enabled and due"
        );
        let scheduled_rows: Vec<_> = super::super::activity(&store, &bot.id, None, 20)
            .unwrap()
            .into_iter()
            .filter(|a| a.kind == "scheduled")
            .collect();
        assert!(scheduled_rows.is_empty(), "deferred 'scheduled' activity row must be removed before exit");
        let kept_bot = super::super::get(&store, &bot.id).unwrap();
        assert_eq!(kept_bot.next_heartbeat_at, Some(due_at));
    }

    // Verify heartbeats hold the same barrier too.
    state.shutdown.store(0, std::sync::atomic::Ordering::SeqCst);
    let resume_hb = tokio::sync::Notify::new();
    let tick_hb = run_tick(
        &state.store,
        &state.shutdown,
        crate::schedules::claim_cleanup(),
        due_at,
        |_| std::future::ready(RunOutcome::Settled),
        |claimed_bot| {
            {
                let store = state.store.lock().unwrap();
                let mid = super::super::get(&store, &claimed_bot.id).unwrap();
                assert_eq!(mid.next_heartbeat_at, heartbeat_after(10, due_at));
            }
            let resume_hb = &resume_hb;
            async move {
                resume_hb.notified().await;
                RunOutcome::Deferred
            }
        },
        || emitted.set(emitted.get() + 1),
    );
    tokio::pin!(tick_hb);
    assert!(futures_util::poll!(tick_hb.as_mut()).is_pending());

    state.shutdown.store(1, std::sync::atomic::Ordering::SeqCst);
    let cleanup_hb = crate::schedules::wait_for_claim_cleanup(tokio::time::Instant::now() + std::time::Duration::from_secs(1));
    tokio::pin!(cleanup_hb);
    assert!(futures_util::poll!(cleanup_hb.as_mut()).is_pending(), "quit barrier must wait for in-flight heartbeat cleanup");

    resume_hb.notify_one();
    assert!(tick_hb.await);
    assert!(futures_util::poll!(cleanup_hb).is_ready());
    let store = state.store.lock().unwrap();
    let restored_bot = super::super::get(&store, &bot.id).unwrap();
    assert_eq!(restored_bot.next_heartbeat_at, Some(due_at), "unstarted heartbeat must be restored due");
}

#[tokio::test]
async fn install_and_automatic_bot_claims_exclude_each_other() {
    let (state, _) = crate::concurrent_task_tests::test_state();
    let root = TempDir(std::env::temp_dir().join(crate::storage::id()));
    std::fs::create_dir_all(&root.0).unwrap();
    let now = 1_767_225_600_000;
    let at = now + MINUTE;
    let (bot, once) = {
        let store = state.store.lock().unwrap();
        let bot = super::super::create(&store, &bot_input("Scout", 10), &root.0).unwrap();
        store.db.execute("UPDATE bots SET next_heartbeat_at=?2 WHERE id=?1", params![bot.id, at]).unwrap();
        let once = create(&store, &bot.id, &ScheduleInput {
            title: "Once".into(), prompt: "Send digest".into(), kind: "once".into(),
            run_at: Some(at), ..Default::default()
        }, "user", now).unwrap();
        (bot, once)
    };
    let cleanup = crate::schedules::claim_cleanup();
    let check_due = || {
        let store = state.store.lock().unwrap();
        let saved = get(&store, &once.id).unwrap();
        assert_eq!((saved.enabled, saved.next_run_at, saved.last_run_at), (true, Some(at), None));
        assert_eq!(super::super::get(&store, &bot.id).unwrap().next_heartbeat_at, Some(at));
    };
    let _updates = crate::app_updates::test_install_lock();
    {
        let mut refused = 0;
        let mut heartbeat = 0;
        assert!(!run_tick(&state.store, &state.shutdown, cleanup, at, |_| {
            assert!(crate::app_updates::test_begin_install(&state).is_err());
            refused += 1;
            std::future::ready(RunOutcome::Deferred)
        }, |_| {
            assert!(crate::app_updates::test_begin_install(&state).is_err());
            heartbeat += 1;
            std::future::ready(RunOutcome::Deferred)
        }, || panic!("deferred")).await);
        assert_eq!((refused, heartbeat), (1, 1));
        check_due();
    }
    {
        let _install = crate::app_updates::test_begin_install(&state).unwrap();
        assert!(!run_tick(&state.store, &state.shutdown, cleanup, at,
            |_| async { panic!("schedule during install") }, |_| async { panic!("heartbeat during install") },
            || panic!("nothing claimed")).await);
        check_due();
    }
    let (mut schedules, mut heartbeats) = (0, 0);
    for expected in [true, false] {
        assert_eq!(run_tick(&state.store, &state.shutdown, cleanup, at, |_| {
            schedules += 1;
            std::future::ready(RunOutcome::Settled)
        }, |_| {
            heartbeats += 1;
            std::future::ready(RunOutcome::Settled)
        }, || {}).await, expected);
    }
    assert_eq!((schedules, heartbeats), (1, 1));
}
