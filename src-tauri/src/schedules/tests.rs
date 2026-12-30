use super::*;
use crate::bots::schedule::{next_run, next_run_on};
use serde_json::{json, Value};

const NOW: i64 = 1_767_225_600_000; // 2026-01-01 00:00 UTC, a Thursday.

fn store() -> Store {
    store_at(std::path::Path::new(":memory:"))
}

fn store_at(path: &std::path::Path) -> Store {
    let store = Store::open(path).unwrap();
    store.db.execute_batch("INSERT INTO projects(id,name,path) VALUES('p1','One','/tmp/one'),('p2','Two','/tmp/two');").unwrap();
    for (id, project, draft) in [("a", "p1", 0), ("b", "p1", 0), ("c", "p2", 0), ("d", "p1", 1)] {
        store
            .db
            .execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,draft) VALUES(?1,?2,?1,'claude','default','ask','idle',0,0,?3)", params![id, project, draft])
            .unwrap();
    }
    store
}

fn input(kind: &str) -> ScheduleInput {
    ScheduleInput { session_id: "a".into(), prompt: "Check the deploy".into(), kind: kind.into(), ..Default::default() }
}

fn once(store: &Store) -> TaskSchedule {
    create(store, &ScheduleInput { run_at: Some(NOW + MINUTE), ..input("once") }, "user", None, NOW).unwrap()
}

/// A valid half-hour recurring schedule, optionally pinned to an agent.
fn every(provider: Option<&str>, model: Option<&str>) -> ScheduleInput {
    ScheduleInput {
        interval_minutes: Some(30),
        agent_provider: provider.map(str::to_owned),
        agent_model: model.map(str::to_owned),
        ..input("interval")
    }
}

#[test]
fn current_schema_has_schedule_tables() {
    let store = store();
    assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), crate::storage::SCHEMA_VERSION);
    assert!(list(&store, None).unwrap().is_empty());
    assert_eq!(settings(&store).unwrap(), SchedulerSettings::default());
}

#[test]
fn version_37_survives_malformed_settings_json() {
    let path = std::env::temp_dir().join(format!("pandacode-schedules-{}.sqlite3", uuid::Uuid::new_v4()));
    let id = {
        let store = store_at(&path);
        let id = once(&store).id;
        store.db.execute_batch("ALTER TABLE task_schedules DROP COLUMN saved_remotely; PRAGMA user_version=36;").unwrap();
        // The CHECK keeps this out today; a damaged or hand-edited file can still carry it.
        store.db.execute_batch("PRAGMA ignore_check_constraints=1; INSERT INTO scheduler_settings(id,content) VALUES(1,'{not json'); PRAGMA ignore_check_constraints=0;").unwrap();
        id
    };
    let store = Store::open(&path).unwrap();
    assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), crate::storage::SCHEMA_VERSION);
    // Version 36 recorded nothing, so a user-made schedule fails closed.
    assert!(saved_remotely(&store, &id).unwrap());
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn version_37_moves_remotely_saved_ids_into_a_column() {
    let path = std::env::temp_dir().join(format!("pandacode-schedules-{}.sqlite3", uuid::Uuid::new_v4()));
    let id = {
        let store = store_at(&path);
        let id = once(&store).id;
        // What version 36 shipped: no column, ids listed in the settings row beside the settings.
        store.db.execute_batch("ALTER TABLE task_schedules DROP COLUMN saved_remotely; PRAGMA user_version=36;").unwrap();
        store.db.execute("INSERT INTO scheduler_settings(id,content) VALUES(1,?1)", [json!({"paused": true, "remoteSaved": [id]}).to_string()]).unwrap();
        id
    };
    let store = Store::open(&path).unwrap();
    assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), crate::storage::SCHEMA_VERSION);
    assert!(saved_remotely(&store, &id).unwrap());
    assert!(settings(&store).unwrap().paused);
    let content: String = store.db.query_row("SELECT content FROM scheduler_settings WHERE id=1", [], |r| r.get(0)).unwrap();
    assert!(!content.contains("remoteSaved"));
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn version_37_marks_user_schedules_but_not_agent_wakeups() {
    let path = std::env::temp_dir().join(format!("pandacode-schedules-{}.sqlite3", uuid::Uuid::new_v4()));
    let (user, agent) = {
        let store = store_at(&path);
        let user = once(&store).id;
        let agent = create(&store, &ScheduleInput { run_at: Some(NOW + MINUTE), ..input("once") }, "agent", None, NOW).unwrap().id;
        store.db.execute_batch("ALTER TABLE task_schedules DROP COLUMN saved_remotely; PRAGMA user_version=36;").unwrap();
        (user, agent)
    };
    let store = Store::open(&path).unwrap();
    assert!(saved_remotely(&store, &user).unwrap(), "fails closed: version 36 never recorded a phone's save");
    assert!(!saved_remotely(&store, &agent).unwrap());
    assert!(REMOTE_TEAM_SKIP.contains("save it again"), "the skip says how to clear the mark");
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_schedule_can_pin_an_agent_and_its_model() {
    let store = store();
    let pinned = create(&store, &every(Some("antigravity"), Some("gemini-3-pro")), "user", None, NOW).unwrap();
    assert_eq!(pinned.agent_provider.as_deref(), Some("antigravity"));
    assert_eq!(pinned.agent_model.as_deref(), Some("gemini-3-pro"));
    let reread = get(&store, &pinned.id).unwrap();
    assert_eq!((reread.agent_provider.as_deref(), reread.agent_model.as_deref()), (Some("antigravity"), Some("gemini-3-pro")));
    // No pin keeps the thread's current agent, and an edit can clear or change it.
    assert_eq!(get(&store, &once(&store).id).unwrap().agent_provider, None);
    update(&store, &pinned.id, &every(Some("codex"), Some("gpt-5.2-codex")), NOW).unwrap();
    assert_eq!(get(&store, &pinned.id).unwrap().agent_provider.as_deref(), Some("codex"));
    // Both empty clears the pin.
    update(&store, &pinned.id, &every(None, None), NOW).unwrap();
    assert_eq!(get(&store, &pinned.id).unwrap().agent_model, None);
}

#[test]
fn an_agent_pin_needs_a_known_harness_and_a_model() {
    let store = store();
    let half = create(&store, &every(Some("codex"), None), "user", None, NOW);
    assert_eq!(half.unwrap_err(), "Pick both an agent and its model, or neither.");
    let model_only = create(&store, &every(None, Some("gpt-5.2-codex")), "user", None, NOW);
    assert_eq!(model_only.unwrap_err(), "Pick both an agent and its model, or neither.");
    let unknown = create(&store, &every(Some("chatgpt"), Some("x")), "user", None, NOW);
    assert!(unknown.unwrap_err().contains("Unknown agent"));
}

#[test]
fn the_agent_plan_skips_threads_this_computer_does_not_run() {
    let store = store();
    let pinned = create(&store, &every(Some("codex"), Some("gpt-5.2-codex")), "user", None, NOW).unwrap();
    let plain = once(&store);
    assert_eq!(super::firing::agent_plan(&plain, crate::SendTarget::Local, false, "claude", false), super::firing::AgentPlan::Keep);
    assert_eq!(
        super::firing::agent_plan(&pinned, crate::SendTarget::Local, false, "claude", false),
        super::firing::AgentPlan::Switch { provider: "codex".into(), model: "gpt-5.2-codex".into(), fallback_from: None }
    );
    assert_eq!(super::firing::agent_plan(&pinned, crate::SendTarget::Team, false, "claude", false), super::firing::AgentPlan::Skip(super::firing::AGENT_TEAM_SKIP.to_owned()));
    assert_eq!(super::firing::agent_plan(&pinned, crate::SendTarget::Mirror, false, "claude", false), super::firing::AgentPlan::Skip(super::firing::AGENT_REMOTE_SKIP.to_owned()));
    assert_eq!(super::firing::agent_plan(&pinned, crate::SendTarget::Local, true, "claude", false), super::firing::AgentPlan::Skip(super::firing::AGENT_CLOUD_SKIP.to_owned()));
}

#[test]
fn a_schedule_keeps_its_ordered_fallbacks_and_refuses_bad_ones() {
    let store = store();
    let choice = |provider: &str, model: &str| super::AgentChoice { provider: provider.into(), model: model.into() };
    let make = |fallbacks: Vec<super::AgentChoice>| ScheduleInput { agent_fallbacks: fallbacks, ..every(Some("claude"), Some("opus")) };
    let fallbacks = vec![choice("codex", "gpt-5.2-codex"), choice("antigravity", "gemini-3-pro")];
    let saved = create(&store, &make(fallbacks.clone()), "user", None, NOW).unwrap();
    assert_eq!(get(&store, &saved.id).unwrap().agent_fallbacks, fallbacks);
    // An edit replaces the list in order, and clearing the leader clears them.
    let flipped = vec![choice("antigravity", "gemini-3-pro"), choice("codex", "gpt-5.2-codex")];
    update(&store, &saved.id, &make(flipped.clone()), NOW).unwrap();
    assert_eq!(get(&store, &saved.id).unwrap().agent_fallbacks, flipped);
    update(&store, &saved.id, &every(None, None), NOW).unwrap();
    assert!(get(&store, &saved.id).unwrap().agent_fallbacks.is_empty());
    assert!(create(&store, &ScheduleInput { agent_fallbacks: fallbacks, ..every(None, None) }, "user", None, NOW).unwrap_err().contains("leader agent"));
    assert!(create(&store, &make(vec![choice("codex", "")]), "user", None, NOW).unwrap_err().contains("every fallback"));
    assert!(create(&store, &make(vec![choice("chatgpt", "x")]), "user", None, NOW).unwrap_err().contains("Unknown agent"));
    assert!(create(&store, &make(vec![choice("claude", "opus")]), "user", None, NOW).unwrap_err().contains("once"));
    assert!(create(&store, &make(vec![choice("codex", "gpt-5.2-codex"), choice("codex", "gpt-5.2-codex")]), "user", None, NOW).unwrap_err().contains("once"));
    let too_many = (0..=super::FALLBACK_LIMIT).map(|i| choice("codex", &format!("model-{i}"))).collect();
    assert!(create(&store, &make(too_many), "user", None, NOW).unwrap_err().contains("at most"));
}

#[test]
fn the_agent_plan_uses_the_first_available_fallback() {
    for (provider, model) in [("claude", "opus"), ("codex", "gpt-5.2-codex")] {
        crate::model_health::model_health_clear(Some(provider.to_owned()), Some(model.to_owned()));
    }
    let store = store();
    let choice = |provider: &str, model: &str| super::AgentChoice { provider: provider.into(), model: model.into() };
    let schedule = create(&store, &ScheduleInput { agent_fallbacks: vec![choice("codex", "gpt-5.2-codex")], ..every(Some("claude"), Some("opus")) }, "user", None, NOW).unwrap();
    // Leader healthy: it runs first and is not a fallback.
    assert_eq!(
        super::firing::agent_plan(&schedule, crate::SendTarget::Local, false, "claude", false),
        super::firing::AgentPlan::Switch { provider: "claude".into(), model: "opus".into(), fallback_from: None }
    );
    // Leader paused after a failure: the fallback runs and says where it fell back from.
    crate::model_health::record_failure("claude", "opus", "usage limit");
    assert_eq!(
        super::firing::agent_plan(&schedule, crate::SendTarget::Local, false, "claude", false),
        super::firing::AgentPlan::Switch { provider: "codex".into(), model: "gpt-5.2-codex".into(), fallback_from: Some("claude · opus".into()) }
    );
    // The thread's own harness out of quota skips the leader even while it is healthy.
    crate::model_health::model_health_clear(Some("claude".into()), Some("opus".into()));
    assert_eq!(
        super::firing::agent_plan(&schedule, crate::SendTarget::Local, false, "claude", true),
        super::firing::AgentPlan::Switch { provider: "codex".into(), model: "gpt-5.2-codex".into(), fallback_from: Some("claude · opus".into()) }
    );
    // No agent left: the skip names each one and why.
    crate::model_health::record_failure("claude", "opus", "usage limit");
    crate::model_health::record_failure("codex", "gpt-5.2-codex", "rate limit");
    let plan = super::firing::agent_plan(&schedule, crate::SendTarget::Local, false, "claude", false);
    let super::firing::AgentPlan::Skip(reason) = plan else { panic!("expected a skip, got {plan:?}") };
    assert!(reason.contains("every agent"), "{reason}");
    assert!(reason.contains("claude · opus"), "{reason}");
    assert!(reason.contains("codex · gpt-5.2-codex"), "{reason}");
    for (provider, model) in [("claude", "opus"), ("codex", "gpt-5.2-codex")] {
        crate::model_health::model_health_clear(Some(provider.to_owned()), Some(model.to_owned()));
    }
}

#[test]
fn switching_an_agent_clears_the_old_harness_limit() {
    let store = store();
    store.db.execute("UPDATE sessions SET limited_at=1,limited_until=?1,resume_at_reset=1 WHERE id='a'", [NOW + 3_600_000]).unwrap();
    store.configure("a", "codex", "gpt-5.2-codex", None).unwrap();
    let session = store.session("a").unwrap();
    assert_eq!((session.provider.as_str(), session.model.as_str()), ("codex", "gpt-5.2-codex"));
    // configure keeps the limit (another harness's reset is not this one's); the schedule path clears it.
    assert!(session.limited_until.is_some());
    store.clear_usage_limit("a").unwrap();
    let cleared = store.session("a").unwrap();
    assert_eq!((cleared.limited_at, cleared.limited_until, cleared.resume_at_reset), (None, None, false));
}

#[test]
fn opening_adds_the_agent_columns_to_an_older_database() {
    let path = std::env::temp_dir().join(format!("pandacode-schedules-{}.sqlite3", uuid::Uuid::new_v4()));
    {
        let store = store_at(&path);
        once(&store);
        // Additive: dropping them leaves `user_version` at 37, and opening restores them.
        store.db.execute_batch("ALTER TABLE task_schedules DROP COLUMN agent_provider; ALTER TABLE task_schedules DROP COLUMN agent_model; ALTER TABLE task_schedules DROP COLUMN agent_fallbacks; PRAGMA user_version=37;").unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0)).unwrap(), crate::storage::SCHEMA_VERSION);
    let schedule = list(&store, None).unwrap().remove(0);
    assert_eq!((schedule.agent_provider, schedule.agent_model), (None, None));
    assert!(schedule.agent_fallbacks.is_empty());
    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn weekly_next_run_picks_listed_days_and_daily_is_unchanged() {
    // Thursday 00:00 UTC: Monday and Friday at 09:00 → Friday the 2nd.
    let friday = next_run_on("weekly", None, Some("09:00"), &[1, 5], NOW, 0).unwrap();
    assert_eq!(friday, NOW + DAY + 9 * 60 * MINUTE);
    // After Friday's slot the next is Monday the 5th.
    assert_eq!(next_run_on("weekly", None, Some("09:00"), &[1, 5], friday, 0).unwrap(), NOW + 4 * DAY + 9 * 60 * MINUTE);
    assert_eq!(next_run_on("weekly", None, Some("09:00"), &[], NOW, 0), None);
    assert_eq!(next_run("daily", None, Some("09:00"), NOW, 0), Some(NOW + 9 * 60 * MINUTE));
    assert_eq!(next_run("weekly", None, Some("09:00"), NOW, 0), None, "bots never get weekly runs");
}

#[test]
fn a_long_message_is_taken_and_a_listing_previews_it() {
    let store = store();
    let long = "x".repeat(100_000);
    create(&store, &ScheduleInput { prompt: long.clone(), interval_minutes: Some(30), session_id: "a".into(), ..input("interval") }, "user", Some("a"), NOW).unwrap();
    assert_eq!(list(&store, Some("a")).unwrap()[0].prompt, long, "kept whole");
    let (listed, _) = tools::dispatch(&store, "a", "pandacode_list_schedules", &json!({"taskId": "a"}), &std::collections::HashSet::new(), false, NOW).unwrap();
    assert_eq!(listed["schedules"][0]["schedule"]["prompt"].as_str().unwrap().chars().count(), tools::PROMPT_PREVIEW + 1);
}

#[test]
fn validation_explains_what_is_wrong() {
    let store = store();
    let error = |input: ScheduleInput| create(&store, &input, "user", None, NOW).unwrap_err();
    assert!(error(ScheduleInput { prompt: " ".into(), ..input("interval") }).contains("message"));
    assert!(error(ScheduleInput { prompt: "x".repeat(crate::MESSAGE_LIMIT), ..input("interval") }).contains("16 MiB"));
    assert!(error(ScheduleInput { title: "t".repeat(121), interval_minutes: Some(30), ..input("interval") }).contains("120"));
    assert!(error(ScheduleInput { interval_minutes: Some(4), ..input("interval") }).contains("5 minutes"));
    assert!(error(ScheduleInput { interval_minutes: Some(10081), ..input("interval") }).contains("5 minutes"));
    assert!(error(ScheduleInput { time_of_day: Some("9am".into()), ..input("daily") }).contains("HH") || error(ScheduleInput { time_of_day: Some("9am".into()), ..input("daily") }).contains("09:30"));
    assert!(error(ScheduleInput { time_of_day: Some("24:00".into()), ..input("daily") }).contains("09:30"));
    assert!(error(ScheduleInput { time_of_day: Some("09:00".into()), ..input("weekly") }).contains("at least one day"));
    assert!(error(ScheduleInput { time_of_day: Some("09:00".into()), days: vec![7], ..input("weekly") }).contains("0 (Sunday)"));
    assert!(error(ScheduleInput { run_at: Some(NOW - 2 * MINUTE), ..input("once") }).contains("passed"));
    assert!(error(ScheduleInput { run_at: Some(NOW + 367 * DAY), ..input("once") }).contains("within a year"));
    assert!(error(ScheduleInput { run_at: Some(NOW + MINUTE), max_runs: Some(0), ..input("once") }).contains("1 to 1000"));
    assert!(error(ScheduleInput { watch_session_id: Some("a".into()), ..input("after") }).contains("itself"));
    assert!(error(ScheduleInput { watch_session_id: Some("c".into()), ..input("after") }).contains("same project"));
    assert!(error(ScheduleInput { session_id: "d".into(), run_at: Some(NOW + MINUTE), ..input("once") }).contains("first message"));
    assert!(error(ScheduleInput { session_id: "zz".into(), ..input("once") }).contains("no longer exists"));
    assert!(error(input("hourly")).contains("Choose once"));

    let weekly = create(&store, &ScheduleInput { time_of_day: Some("9:05".into()), days: vec![5, 1, 5], ..input("weekly") }, "user", None, NOW).unwrap();
    assert_eq!((weekly.title.as_str(), weekly.time_of_day.as_deref(), weekly.days.clone()), ("Check the deploy", Some("09:05"), vec![1, 5]));
    assert_eq!(cadence(&weekly), "Mon, Fri at 09:05");
    let after = create(&store, &ScheduleInput { watch_session_id: Some("b".into()), only_on_success: true, ..input("after") }, "user", None, NOW).unwrap();
    assert_eq!((after.next_run_at, after.watch_session_title.as_deref(), after.project_name.as_str()), (None, Some("b"), "One"));
    assert_eq!(cadence(&after), "After “b” succeeds");
    // Sorted by next run, never-due last.
    assert_eq!(list(&store, Some("a")).unwrap().iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(), ["weekly", "after"]);
}

#[test]
fn due_selection_waits_while_paused() {
    let store = store();
    let schedule = once(&store);
    assert!(due(&store, NOW).unwrap().is_empty());
    assert_eq!(due(&store, NOW + MINUTE).unwrap(), vec![schedule.clone()]);
    set_settings(&store, &SchedulerSettings { paused: true, ..Default::default() }).unwrap();
    assert!(due(&store, NOW + DAY).unwrap().is_empty());
    set_settings(&store, &SchedulerSettings::default()).unwrap();
    // Still due after the pause, and once only however late.
    assert_eq!(due(&store, NOW + DAY).unwrap().len(), 1);
    set_enabled(&store, &schedule.id, false, NOW).unwrap();
    assert!(due(&store, NOW + DAY).unwrap().is_empty());
}

#[test]
fn advance_counts_runs_and_stops_at_max_runs() {
    let store = store();
    let first = once(&store);
    let ran = advance(&store, &first, NOW + MINUTE, false).unwrap();
    assert_eq!((ran.run_count, ran.enabled, ran.next_run_at, ran.last_run_at), (1, false, None, Some(NOW + MINUTE)));

    let every = create(&store, &ScheduleInput { interval_minutes: Some(30), max_runs: Some(2), ..input("interval") }, "agent", Some("a"), NOW).unwrap();
    // Three hours late: one run, the next slot counted from now.
    let late = NOW + 3 * 60 * MINUTE;
    let one = advance(&store, &every, late, false).unwrap();
    assert_eq!((one.run_count, one.enabled, one.next_run_at), (1, true, Some(late + 30 * MINUTE)));
    let local = |at: i64| {
        use chrono::TimeZone;
        chrono::Local.timestamp_millis_opt(at).unwrap().format("%Y-%m-%d %H:%M").to_string()
    };
    assert_eq!(
        message(&one, false, late),
        format!("Check the deploy\n\n{TRACE_HEADER}: Check the deploy\nSchedule ID: {} · every 30 min · run 1 of 2 · set by this thread's agent\nTrigger: clock time reached · local time {}\nYou set this earlier in this thread. Pick up where you left off; cancel it with pandacode_cancel_schedule if it is no longer needed.", every.id, local(late))
    );
    let two = advance(&store, &one, late + 30 * MINUTE, false).unwrap();
    assert_eq!((two.run_count, two.enabled, two.next_run_at), (2, false, None));
    assert!(due(&store, late + DAY).unwrap().is_empty());
    assert!(set_enabled(&store, &two.id, true, NOW).unwrap_err().contains("all its runs"));
    assert!(message(&ran, true, NOW).contains(&format!("· once · run 1 · set by the user · started with Run now\nTrigger: Run now · local time {}", local(NOW))));
    assert!(update(&store, &two.id, &ScheduleInput { interval_minutes: Some(30), max_runs: Some(2), ..input("interval") }, NOW).unwrap_err().contains("already run 2 times"));
}

#[test]
fn after_triggers_wait_for_the_clock_loop_and_hold_while_paused() {
    let store = store();
    let after = create(&store, &ScheduleInput { watch_session_id: Some("b".into()), only_on_success: true, ..input("after") }, "user", None, NOW).unwrap();
    assert_eq!(trigger(&store, "b", false, NOW).unwrap(), 0, "only on success");
    assert_eq!(trigger(&store, "a", true, NOW).unwrap(), 0);
    set_settings(&store, &SchedulerSettings { paused: true, ..Default::default() }).unwrap();
    assert_eq!(trigger(&store, "b", true, NOW).unwrap(), 1);
    assert!(due(&store, NOW + DAY).unwrap().is_empty(), "held while paused");
    // A second finish coalesces into the same pending run.
    trigger(&store, "b", true, NOW + 10_000).unwrap();
    set_settings(&store, &SchedulerSettings::default()).unwrap();
    let pending = due(&store, NOW + DAY).unwrap();
    assert_eq!((pending.len(), pending[0].next_run_at, pending[0].trigger_ok), (1, Some(NOW), Some(true)));
    let fired = advance(&store, &pending[0], NOW + DAY, false).unwrap();
    assert_eq!((fired.enabled, fired.next_run_at, fired.trigger_ok), (true, None, Some(true)));
    assert!(message(&fired, false, NOW).contains("\nTrigger: “b” (b) finished successfully · local time "));
    assert!(message(&fired, false, NOW).contains("· after “b” succeeds · run 1 · set by the user\n"));
    // The next trigger waits 30 s after that run.
    trigger(&store, "b", true, NOW + DAY + 1_000).unwrap();
    assert_eq!(get(&store, &after.id).unwrap().next_run_at, Some(NOW + DAY + 30_000));
}

#[test]
fn after_schedules_that_would_loop_are_refused() {
    let store = store();
    // a runs after b; then b after a would loop.
    let first = create(&store, &ScheduleInput { watch_session_id: Some("b".into()), ..input("after") }, "user", None, NOW).unwrap();
    let error = create(&store, &ScheduleInput { session_id: "b".into(), watch_session_id: Some("a".into()), ..input("after") }, "user", None, NOW).unwrap_err();
    assert!(error.starts_with("This would loop:"), "{error}");
    // Editing the first schedule itself is not a loop with itself.
    update(&store, &first.id, &ScheduleInput { watch_session_id: Some("b".into()), ..input("after") }, NOW).unwrap();
    // With the first off, the reverse is fine, and turning the first back on is refused.
    set_enabled(&store, &first.id, false, NOW).unwrap();
    create(&store, &ScheduleInput { session_id: "b".into(), watch_session_id: Some("a".into()), ..input("after") }, "user", None, NOW).unwrap();
    assert!(set_enabled(&store, &first.id, true, NOW).unwrap_err().starts_with("This would loop:"));
}

#[test]
fn zoned_next_run_rechecks_the_offset_at_the_slot() {
    use crate::bots::schedule::next_run_zoned;
    // The offset moves from +0 to +1 h at NOW + 5 h; a 09:00 run must stay 09:00 local.
    let shift = NOW + 5 * 60 * MINUTE;
    let offset_at = |at: i64| if at >= shift { 60 * MINUTE } else { 0 };
    assert_eq!(next_run_zoned("daily", None, Some("09:00"), &[], NOW, offset_at), Some(NOW + 8 * 60 * MINUTE));
    assert_eq!(next_run_on("daily", None, Some("09:00"), &[], NOW, 0), Some(NOW + 9 * 60 * MINUTE), "fixed offset unchanged");
    assert_eq!(next_run_zoned("interval", Some(30), None, &[], NOW, offset_at), Some(NOW + 30 * MINUTE));
}

#[test]
fn runs_keep_the_newest_200_per_thread_and_survive_deletion() {
    let store = store();
    let schedule = once(&store);
    for at in 0..205 {
        record_run(&store, &schedule, NOW + at, "started", "", false).unwrap();
    }
    let kept = runs(&store, Some("a"), None, 500).unwrap();
    assert_eq!(kept.len(), 200);
    assert_eq!(kept[0].at, NOW + 204);
    assert_eq!(kept[199].at, NOW + 5);
    delete(&store, &schedule.id).unwrap();
    assert_eq!(runs(&store, None, Some(&schedule.id), 5).unwrap().len(), 5);
}

#[test]
fn failures_turn_a_schedule_off_after_three() {
    let store = store();
    let schedule = once(&store);
    assert_eq!(note_outcome(&store, &schedule, Some("Boom.")).unwrap(), "Boom.");
    note_outcome(&store, &schedule, Some("Boom.")).unwrap();
    assert!(note_outcome(&store, &schedule, Some("Boom.")).unwrap().contains("Turned off after 3 failures"));
    assert!(!get(&store, &schedule.id).unwrap().enabled);
}

#[test]
fn agent_tools_respect_scope_limits_and_defaults() {
    let store = store();
    let running: std::collections::HashSet<String> = ["b".to_owned()].into();
    let call = |session: &str, name: &str, args: Value| tools::dispatch(&store, session, name, &args, &running, false, NOW);
    let (made, changed) = call("a", "pandacode_schedule_wakeup", json!({"note": "Poll CI", "kind": "interval", "intervalMinutes": 60})).unwrap();
    assert_eq!(changed.as_deref(), Some("a"));
    assert_eq!(made["scheduled"]["schedule"]["maxRuns"], 20);
    assert_eq!(made["scheduled"]["schedule"]["createdBy"], "agent");
    let id = made["scheduled"]["id"].as_str().unwrap().to_owned();
    assert!(call("a", "pandacode_schedule_message", json!({"taskId": "c", "text": "hi", "inMinutes": 5})).unwrap_err().contains("another project"));
    assert!(call("a", "pandacode_schedule_message", json!({"taskId": "a", "text": "hi", "inMinutes": 5})).unwrap_err().contains("wakeup"));
    let (sent, _) = call("a", "pandacode_schedule_message", json!({"taskId": "b", "text": "Rebase", "at": "2026-01-01T05:00:00Z"})).unwrap();
    assert_eq!(sent["scheduled"]["schedule"]["nextRunAt"], NOW + 5 * 60 * MINUTE);
    assert!(call("b", "pandacode_cancel_schedule", json!({"scheduleId": id})).unwrap_err().contains("only schedules"));
    let (listed, _) = call("a", "pandacode_list_schedules", json!({})).unwrap();
    assert_eq!(listed["schedules"].as_array().unwrap().len(), 2);
    assert_eq!(listed["thisTaskId"], "a");
    assert!(listed["nowLocal"].is_string());
    let tasks = listed["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2, "same project, no drafts: {tasks:?}");
    assert!(tasks.iter().any(|task| task["id"] == "b" && task["running"] == true));
    let user = create(&store, &ScheduleInput { run_at: Some(NOW + MINUTE), ..input("once") }, "user", None, NOW).unwrap();
    assert!(call("a", "pandacode_cancel_schedule", json!({"scheduleId": user.id})).unwrap_err().contains("Settings → Schedules"));
    delete(&store, &user.id).unwrap();
    assert!(call("a", "pandacode_schedule_wakeup", json!({"note": "x"})).unwrap_err().contains("inMinutes"));

    set_settings(&store, &SchedulerSettings { agent_limit_per_task: 2, ..Default::default() }).unwrap();
    assert!(call("a", "pandacode_schedule_wakeup", json!({"note": "x", "inMinutes": 5})).unwrap_err().contains("limit 2"));
    call("a", "pandacode_cancel_schedule", json!({"scheduleId": id})).unwrap();
    assert!(get(&store, &id).is_err());
    assert!(tools::self_scoped("pandacode_schedule_wakeup") && !tools::self_scoped("pandacode_schedule_message") && !tools::self_scoped("pandacode_open_browser"));
}

#[test]
fn messages_from_another_thread_say_where_they_came_from() {
    let store = store();
    let running = std::collections::HashSet::new();
    let (made, _) = tools::dispatch(&store, "b", "pandacode_schedule_message", &json!({"taskId": "a", "text": "Rebase now", "inMinutes": 5}), &running, false, NOW).unwrap();
    let schedule = get(&store, made["scheduled"]["id"].as_str().unwrap()).unwrap();
    let text = message(&advance(&store, &schedule, NOW, true).unwrap(), true, NOW);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "Rebase now");
    assert_eq!(lines[2], format!("{TRACE_HEADER}: Rebase now"));
    assert_eq!(lines[3], format!("Schedule ID: {} · once · run 1 · set by an agent in “b” (b) · started with Run now", schedule.id));
    assert!(lines[4].starts_with("Trigger: Run now · local time "));
    assert_eq!(lines[5], "From: “b” (b). Reply there with pandacode_schedule_message if useful.");
    assert_eq!(lines.len(), 6);
}

#[test]
fn at_accepts_rfc3339_naive_local_and_clock_times() {
    use chrono::TimeZone;
    let naive = chrono::Local.from_local_datetime(&chrono::NaiveDate::from_ymd_opt(2026, 3, 4).unwrap().and_hms_opt(10, 30, 0).unwrap()).earliest().unwrap().timestamp_millis();
    assert_eq!(tools::parse_at("2026-03-04T10:30", NOW), Some(naive));
    assert_eq!(tools::parse_at("2026-03-04 10:30", NOW), Some(naive));
    assert_eq!(tools::parse_at("2026-01-01T05:00:00Z", NOW), Some(NOW + 5 * 60 * MINUTE));
    let clock = tools::parse_at("23:15", NOW).unwrap();
    assert!(clock > NOW && clock <= NOW + DAY + 60 * MINUTE);
    assert_eq!(tools::parse_at("soon", NOW), None);
}

#[test]
fn workflow_steps_arm_only_after_their_previous_step_ran() {
    let store = store();
    // Step 1: when b finishes, wake a. Step 2: when a finishes after step 1, wake b.
    let one = create(&store, &ScheduleInput { watch_session_id: Some("b".into()), workflow_id: Some("wf".into()), ..input("after") }, "user", None, NOW).unwrap();
    let two_input = ScheduleInput { session_id: "b".into(), watch_session_id: Some("a".into()), workflow_id: Some("wf".into()), chain_from_id: Some(one.id.clone()), ..input("after") };
    // A plain b-after-a would loop with step 1; validation sees the chain too.
    assert!(create(&store, &two_input, "user", None, NOW).unwrap_err().starts_with("This would loop:"));
    set_enabled(&store, &one.id, false, NOW).unwrap();
    let two = create(&store, &two_input, "user", None, NOW).unwrap();
    assert_eq!((two.workflow_id.as_deref(), two.chain_from_id.as_deref()), (Some("wf"), Some(one.id.as_str())));
    // An unrelated end of a's turn does not arm step 2.
    assert_eq!(trigger(&store, "a", true, NOW).unwrap(), 0);
    // Once step 1 has run, a's next turn end arms step 2 once.
    store.db.execute("UPDATE task_schedules SET last_run_at=?2 WHERE id=?1", params![one.id, NOW + 1_000]).unwrap();
    // Step 1's message was queued behind a busy turn: that earlier turn's end does not arm step 2.
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES('a','user','earlier',?1)", [NOW]).unwrap();
    assert_eq!(trigger(&store, "a", true, NOW + 1_500).unwrap(), 0);
    // The turn that read step 1's message ends: step 2 arms.
    store.db.execute("INSERT INTO messages(session_id,role,content,created_at) VALUES('a','user','step 1',?1)", [NOW + 1_200]).unwrap();
    assert_eq!(trigger(&store, "a", true, NOW + 2_000).unwrap(), 1);
    let fired = advance(&store, &due(&store, NOW + 2_000).unwrap()[0], NOW + 3_000, false).unwrap();
    assert_eq!(fired.id, two.id);
    assert_eq!(trigger(&store, "a", true, NOW + 60_000).unwrap(), 0, "one run per pass");

    let bad = |chain: &str, watch: &str| create(&store, &ScheduleInput { session_id: "b".into(), watch_session_id: Some(watch.into()), chain_from_id: Some(chain.into()), ..input("after") }, "user", None, NOW).unwrap_err();
    assert!(bad("nope", "a").contains("no longer exists"));
    assert!(bad(&two.id, "a").contains("watch the thread its previous step wakes"));
    assert!(create(&store, &ScheduleInput { chain_from_id: Some(one.id.clone()), run_at: Some(NOW + MINUTE), ..input("once") }, "user", None, NOW).unwrap_err().contains("Only an after schedule"));
    assert!(create(&store, &ScheduleInput { workflow_id: Some("w".repeat(65)), run_at: Some(NOW + MINUTE), ..input("once") }, "user", None, NOW).unwrap_err().contains("64"));
}

#[test]
fn console_only_threads_stay_due_without_advancing() {
    let store = store();
    let schedule = once(&store);
    let held: std::collections::HashSet<String> = ["a".to_owned()].into();
    assert!(firing::take_due(&store, NOW + MINUTE, &held).unwrap().is_empty());
    let still = get(&store, &schedule.id).unwrap();
    assert_eq!((still.run_count, still.enabled, still.next_run_at), (0, true, Some(NOW + MINUTE)));
    assert!(runs(&store, Some("a"), None, 10).unwrap().is_empty());
    let fired = firing::take_due(&store, NOW + MINUTE, &Default::default()).unwrap();
    assert_eq!(fired.len(), 1);
    // A second pass over the same snapshot cannot run it again.
    assert!(advance(&store, &schedule, NOW + MINUTE, false).is_err());
}

#[test]
fn agent_timing_infers_the_kind_and_after_defaults_to_one_run() {
    let infer = |args: Value| tools::timing_input(&args, NOW).map(|input| input.kind);
    assert_eq!(infer(json!({"afterTaskId": "b"})).unwrap(), "after");
    assert_eq!(infer(json!({"days": [1], "timeOfDay": "09:00"})).unwrap(), "weekly");
    assert_eq!(infer(json!({"intervalMinutes": 30})).unwrap(), "interval");
    assert_eq!(infer(json!({"timeOfDay": "09:00"})).unwrap(), "daily");
    assert_eq!(infer(json!({"inMinutes": 5})).unwrap(), "once");
    assert!(infer(json!({"days": [1]})).unwrap_err().contains("needs timeOfDay"));
    assert!(infer(json!({"kind": "interval"})).unwrap_err().contains("needs intervalMinutes"));
    assert!(infer(json!({"kind": "after"})).unwrap_err().contains("needs afterTaskId"));

    let store = store();
    let running = std::collections::HashSet::new();
    let call = |name: &str, args: Value| tools::dispatch(&store, "a", name, &args, &running, false, NOW);
    let (made, _) = call("pandacode_schedule_wakeup", json!({"note": "Review b", "afterTaskId": "b"})).unwrap();
    assert_eq!((made["scheduled"]["schedule"]["kind"].as_str(), made["scheduled"]["schedule"]["maxRuns"].as_i64()), (Some("after"), Some(1)));
    assert_eq!(made["scheduled"]["stopsAfter"], "runs once; pass maxRuns for repeats");
    let (every, _) = call("pandacode_schedule_wakeup", json!({"note": "Poll", "intervalMinutes": 30})).unwrap();
    assert_eq!(every["scheduled"]["stopsAfter"], "stops after 20 runs; pass maxRuns up to 1000 to keep going");
    assert!(call("pandacode_schedule_wakeup", json!({"note": "x", "afterTaskId": "a"})).unwrap_err().contains("its own turn end"));
    assert!(call("pandacode_schedule_message", json!({"taskId": "zz", "text": "x", "inMinutes": 5})).unwrap_err().starts_with("No thread"));
}

#[test]
fn a_remotely_saved_schedule_rechecks_the_team_gate_when_it_fires() {
    let store = store();
    let schedule = once(&store);
    assert_eq!(remote_team_gate(&store, &schedule, false).unwrap(), None, "saved on the desktop");
    mark_saved_remotely(&store, &schedule.id, true).unwrap();
    assert_eq!(remote_team_gate(&store, &schedule, false).unwrap(), None, "no team yet");
    // The thread came to lead a team after the phone saved the schedule.
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES('a','{}')", []).unwrap();
    assert_eq!(remote_team_gate(&store, &schedule, false).unwrap(), Some(REMOTE_TEAM_SKIP));
    assert_eq!(remote_team_gate(&store, &schedule, true).unwrap(), None, "full access for remote tasks is on");
    // Saving the user's settings keeps the record.
    set_settings(&store, &SchedulerSettings { paused: true, ..Default::default() }).unwrap();
    assert!(saved_remotely(&store, &schedule.id).unwrap());
    assert!(settings(&store).unwrap().paused);
    // Saved again on the desktop: it fires.
    mark_saved_remotely(&store, &schedule.id, false).unwrap();
    assert_eq!(remote_team_gate(&store, &schedule, false).unwrap(), None);
    // A deleted schedule leaves no record.
    mark_saved_remotely(&store, &schedule.id, true).unwrap();
    delete(&store, &schedule.id).unwrap();
    assert!(!saved_remotely(&store, &schedule.id).unwrap());
}

#[test]
fn an_agents_message_to_another_thread_is_gated_like_a_remote_save_while_hosting() {
    let store = store();
    let running = std::collections::HashSet::new();
    let send = |hosting: bool| {
        let (made, _) = tools::dispatch(&store, "b", "pandacode_schedule_message", &json!({"taskId": "a", "text": "Go", "inMinutes": 5}), &running, hosting, NOW).unwrap();
        get(&store, made["scheduled"]["id"].as_str().unwrap()).unwrap()
    };
    store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES('a','{}')", []).unwrap();
    // A phone may be driving b, which messages lead a: the fire-time gate holds.
    let hosted = send(true);
    assert!(saved_remotely(&store, &hosted.id).unwrap());
    assert_eq!(remote_team_gate(&store, &hosted, false).unwrap(), Some(REMOTE_TEAM_SKIP));
    assert_eq!(remote_team_gate(&store, &hosted, true).unwrap(), None);
    // Not hosting: no phone can drive b.
    let local = send(false);
    assert_eq!(remote_team_gate(&store, &local, false).unwrap(), None);
    // A wakeup for the agent's own thread stays as it was.
    let (made, _) = tools::dispatch(&store, "a", "pandacode_schedule_wakeup", &json!({"note": "x", "inMinutes": 5}), &running, true, NOW).unwrap();
    assert!(!saved_remotely(&store, made["scheduled"]["id"].as_str().unwrap()).unwrap());
}

#[test]
fn a_remote_save_and_its_mark_land_together_or_not_at_all() {
    let store = store();
    let at = ScheduleInput { run_at: Some(NOW + MINUTE), ..input("once") };
    let made = create_marked(&store, &at, true, NOW).unwrap();
    assert!(saved_remotely(&store, &made.id).unwrap());
    // A failing mark rolls the row write back: no enabled schedule without its mark.
    store.db.execute_batch("CREATE TRIGGER reject_mark BEFORE UPDATE OF saved_remotely ON task_schedules BEGIN SELECT RAISE(ABORT,'injected mark failure'); END;").unwrap();
    assert!(create_marked(&store, &at, true, NOW).unwrap_err().contains("injected mark failure"));
    let count: i64 = store.db.query_row("SELECT COUNT(*) FROM task_schedules", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    let edit = ScheduleInput { prompt: "Changed".into(), ..at };
    assert!(update_marked(&store, &made.id, &edit, false, NOW).unwrap_err().contains("injected mark failure"));
    assert_eq!(get(&store, &made.id).unwrap().prompt, "Check the deploy");
    assert!(saved_remotely(&store, &made.id).unwrap());
}

#[test]
fn an_agents_remote_message_and_its_mark_land_together_or_not_at_all() {
    let store = store();
    let running = std::collections::HashSet::new();
    store.db.execute_batch("CREATE TRIGGER reject_mark BEFORE UPDATE OF saved_remotely ON task_schedules BEGIN SELECT RAISE(ABORT,'injected mark failure'); END;").unwrap();
    let failed = tools::dispatch(&store, "b", "pandacode_schedule_message", &json!({"taskId": "a", "text": "Go", "inMinutes": 5}), &running, true, NOW).unwrap_err();
    assert!(failed.contains("injected mark failure"), "{failed}");
    let count: i64 = store.db.query_row("SELECT COUNT(*) FROM task_schedules", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0, "no unmarked schedule left behind");
}
