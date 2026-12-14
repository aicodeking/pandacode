use super::*;
use std::future::ready;

#[tokio::test]
async fn console_deferred_bot_does_not_starve_a_later_due_bot() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let now = 1_767_225_600_000;
    let due_at = now + MINUTE;
    let (held, runnable) = {
        let store = state.store.lock().unwrap();
        for bot in ["held", "runnable"] {
            store.db.execute(
                "INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at)
                 VALUES (?1,?1,?2,'codex','default','ask',?3,?3)",
                params![bot, project, now],
            ).unwrap();
        }
        let schedule = |bot, at| {
            create(
                &store,
                bot,
                &ScheduleInput {
                    prompt: "Check the build".into(),
                    kind: "once".into(),
                    run_at: Some(at),
                    ..Default::default()
                },
                "user",
                now,
            ).unwrap()
        };
        let held = (0..40).map(|_| schedule("held", due_at)).collect::<Vec<_>>();
        (held, schedule("runnable", due_at + 1))
    };

    let mut started = Vec::new();
    let claim_cleanup = crate::schedules::ClaimCleanup::new();
    let fired = run_tick(
        &state.store,
        &state.shutdown,
        &claim_cleanup,
        due_at + 1,
        |schedule| {
            if schedule.bot_id == "held" {
                return ready(RunOutcome::Deferred);
            }
            started.push(schedule.id);
            ready(RunOutcome::Settled)
        },
        |_| async { panic!("no heartbeat is armed") },
        || {},
    ).await;
    assert_eq!(started.as_slice(), std::slice::from_ref(&runnable.id));
    assert!(fired);

    let store = state.store.lock().unwrap();
    for schedule in held {
        let kept = get(&store, &schedule.id).unwrap();
        assert_eq!((kept.enabled, kept.next_run_at, kept.last_run_at), (true, Some(due_at), None));
    }
    let consumed = get(&store, &runnable.id).unwrap();
    assert_eq!((consumed.enabled, consumed.next_run_at), (false, None));
}
