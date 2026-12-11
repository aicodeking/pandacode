use super::*;

const NOW: i64 = 1_767_225_600_000;

#[test]
fn an_idle_scheduler_waits_for_a_change_and_a_due_one_wakes_on_time() {
    assert_eq!(tick_wait(None, NOW), None, "nothing armed: wait for a notification without a deadline");
    assert_eq!(tick_wait(Some(NOW + 2_000), NOW), Some(Duration::from_secs(2)), "wakes when a near run comes due");
    assert_eq!(tick_wait(Some(NOW + 5_000), NOW), Some(Duration::from_secs(5)), "preserves exact short waits");
    let cap = Duration::from_secs(MAX_FUTURE_WAIT_SECONDS);
    assert_eq!(tick_wait(Some(NOW + 120_000), NOW), Some(Duration::from_secs(120).min(cap)), "waits under the cap stay exact");
    assert_eq!(tick_wait(Some(NOW + 12 * 60 * MINUTE), NOW), Some(cap), "distant 12 h schedule caps");
    assert_eq!(tick_wait(Some(NOW + DAY), NOW), Some(cap), "distant 24 h schedule caps");
    // Only macOS reports a wake (`power::on_wake`); elsewhere the old tick bounds suspend lateness.
    assert_eq!(MAX_FUTURE_WAIT_SECONDS, if cfg!(target_os = "macos") { 300 } else { TICK_SECONDS });
    let cadence = Some(Duration::from_secs(TICK_SECONDS));
    assert_eq!(tick_wait(Some(NOW - 1), NOW), cadence, "a run that could not fire is retried, not spun on");
}

#[tokio::test]
async fn notifications_before_start_and_during_a_tick_wake_the_scheduler() {
    let store = Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap());
    let shutdown = AtomicU8::new(0);
    let changed = tokio::sync::Notify::new();
    changed.notify_one();
    let ticks = std::cell::Cell::new(0);
    let scheduler = run_loop(&store, &shutdown, &changed, || {
        let count = ticks.get() + 1;
        ticks.set(count);
        if count == 2 {
            changed.notify_one();
        }
        std::future::ready(())
    });
    tokio::pin!(scheduler);
    assert!(futures_util::poll!(scheduler).is_pending());
    assert_eq!(ticks.get(), 3, "one startup tick and one tick per stored permit");
}

#[tokio::test]
async fn shutdown_stops_the_scheduler_loop_without_extra_ticks() {
    let store = Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap());
    let shutdown = AtomicU8::new(1);
    let changed = tokio::sync::Notify::new();
    let ticks = std::cell::Cell::new(0);
    run_loop(&store, &shutdown, &changed, || {
        ticks.set(ticks.get() + 1);
        std::future::ready(())
    })
    .await;
    assert_eq!(ticks.get(), 0, "already shutting down: must exit before ticking");

    shutdown.store(0, Ordering::SeqCst);
    let scheduler = run_loop(&store, &shutdown, &changed, || {
        ticks.set(ticks.get() + 1);
        std::future::ready(())
    });
    tokio::pin!(scheduler);
    assert!(futures_util::poll!(scheduler.as_mut()).is_pending());
    assert_eq!(ticks.get(), 1);
    shutdown.store(1, Ordering::SeqCst);
    changed.notify_one();
    assert!(futures_util::poll!(scheduler).is_ready());
    assert_eq!(ticks.get(), 1, "waking for shutdown must exit without another tick");
}

#[tokio::test]
async fn a_poisoned_store_stops_the_scheduler_loop() {
    let store = Mutex::new(Store::open(std::path::Path::new(":memory:")).unwrap());
    let shutdown = AtomicU8::new(0);
    std::thread::scope(|scope| {
        let poison = scope.spawn(|| {
            let _guard = store.lock().unwrap();
            panic!("poison the scheduler store");
        });
        assert!(poison.join().is_err());
    });
    let mut ticks = 0;
    run_loop(&store, &shutdown, &tokio::sync::Notify::new(), || {
        ticks += 1;
        assert_eq!(ticks, 1, "the scheduler retried after the store was poisoned");
        std::future::ready(())
    }).await;
    assert_eq!(ticks, 1);
}

#[test]
fn only_enabled_unfinished_schedules_arm_the_loop() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    store.db.execute_batch("INSERT INTO projects(id,name,path) VALUES('p1','One','/tmp/one');
        INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at) VALUES('a','p1','a','claude','default','ask','idle',0,0);").unwrap();
    assert_eq!(next_armed(&store).unwrap(), None);
    let input = ScheduleInput { session_id: "a".into(), prompt: "Check".into(), kind: "once".into(), run_at: Some(NOW + MINUTE), ..Default::default() };
    let schedule = create(&store, &input, "user", None, NOW).unwrap();
    assert_eq!(next_armed(&store).unwrap(), schedule.next_run_at);
    store.db.execute("UPDATE task_schedules SET enabled=0", []).unwrap();
    assert_eq!(next_armed(&store).unwrap(), None, "a disabled schedule leaves the loop idle");
    store.db.execute("UPDATE task_schedules SET enabled=1", []).unwrap();
    set_settings(&store, &SchedulerSettings { paused: true, ..SchedulerSettings::default() }).unwrap();
    assert_eq!(next_armed(&store).unwrap(), None, "a paused scheduler waits for a change");
}
