//! A team turn that goes silent is stopped, so one hung tool call cannot block the team, and a turn
//! whose end was never recorded is settled, so nothing waits forever for an event that was missed.
use super::*;

/// Claude's longest tool timeout is 10 minutes, so a turn with no event for twice that
/// is stuck. Approvals and questions that wait on the user never count as silence.
pub(crate) const SILENCE_MINUTES: i64 = 20;
const SILENCE_LIMIT_MS: i64 = SILENCE_MINUTES * 60 * 1000;
const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
/// A tick this late means the computer slept (or its clock jumped): the wall clock moved, harnesses did not.
const SLEEP_GAP_MS: i64 = 3 * CHECK_EVERY.as_secs() as i64 * 1000;
/// How long a run may read as running with no process before it counts as lost. The scheduler claims
/// a run and registers it in `prepare_task_run_in_project` with no await in between (the one await on
/// that path, `prepare_command` for `/` prompts, is skipped for team launches), so only lock waits
/// separate them, and everything slow (cloud setup, harness startup) happens after the agent is
/// registered. A claim this old with no agent is no launch in progress; even if a launch did arrive
/// later, `validate_admission` refuses it once the worker is no longer `running`.
pub(super) const ORPHAN_AFTER_MS: i64 = 60 * 1000;
/// The error of a worker settled by `reap_orphans`; also marks the run as not the model's failure.
pub(super) const ORPHANED: &str = "The run ended without reporting back.";
/// Woken whenever a team becomes active or wakes, so the watchdog sleeps with 0 wakeups when idle.
static WATCHDOG_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
const ACTIVE_TEAMS_SQL: &str = "SELECT session_id, status FROM architect_team_status WHERE status IN ('running','waiting','__stale__')";

pub(crate) fn notify() {
    WATCHDOG_WAKE.notify_one();
}

pub(super) fn active_team_ids(store: &Store) -> Result<Vec<String>> {
    let candidates: Vec<(String, String)> = {
        let mut query = store.db.prepare_cached(ACTIVE_TEAMS_SQL).map_err(|e| e.to_string())?;
        let rows = query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())?
    };
    let mut active = Vec::with_capacity(candidates.len());
    for (sid, status) in candidates {
        if status == storage::TEAM_STATUS_STALE {
            if store.repair_team_status(&sid)?.is_some_and(|repaired| super::active(&repaired)) {
                active.push(sid);
            }
        } else {
            active.push(sid);
        }
    }
    Ok(active)
}

/// Whether the watchdog has any active work: any running agent or any active team in SQLite.
pub(super) fn has_active_work(state: &AppState) -> Result<bool> {
    if !crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.is_empty() {
        return Ok(true);
    }
    let store = state.store.lock().map_err(|e| e.to_string())?;
    Ok(!active_team_ids(&store)?.is_empty())
}

pub(crate) fn architect_note() -> String {
    format!("The architect's turn was stopped after {SILENCE_MINUTES} minutes without any output.")
}
pub(crate) fn worker_note() -> String {
    format!("No output for {SILENCE_MINUTES} minutes, so PandaCode stopped this worker. Check its changes in the checkout, or follow up.")
}

async fn watch_loop(
    state: &AppState,
    wake_signal: &tokio::sync::Notify,
    mut now_fn: impl FnMut() -> i64,
    mut notify_team: impl FnMut(&TeamSnapshot),
    mut kick_scheduler: impl FnMut(),
) {
    let mut last_tick = now_fn();
    // One-time startup wait off the launch path, then settle stale inactive-team workers once.
    if state.shutdown.load(Ordering::SeqCst) != 0 {
        return;
    }
    tokio::select! {
        _ = tokio::time::sleep(CHECK_EVERY) => {}
        _ = wake_signal.notified() => {}
    }
    if state.shutdown.load(Ordering::SeqCst) != 0 {
        return;
    }
    match settle_stale(state, &mut notify_team) {
        Ok(0) => {}
        Ok(n) => eprintln!("Team watchdog: settled {n} workers of inactive teams saved as running"),
        Err(error) => eprintln!("Team watchdog: {error}"),
    }
    let mut check_now = true;
    loop {
        if state.shutdown.load(Ordering::SeqCst) != 0 {
            break;
        }
        // Register before checking active work so a concurrent notify can never be lost.
        let notified = wake_signal.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let active = match has_active_work(state) {
            Ok(active) => active,
            Err(error) => {
                eprintln!("Team watchdog: {error}");
                true
            }
        };
        if state.shutdown.load(Ordering::SeqCst) != 0 {
            break;
        }
        if !active {
            notified.await;
            last_tick = now_fn();
            check_now = true;
            continue;
        }
        if !std::mem::take(&mut check_now) {
            let deadline = tokio::time::Instant::now() + CHECK_EVERY;
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {}
                _ = notified => {
                    while state.shutdown.load(Ordering::SeqCst) == 0 {
                        tokio::select! {
                            _ = tokio::time::sleep_until(deadline) => break,
                            _ = wake_signal.notified() => {}
                        }
                    }
                }
            }
            if state.shutdown.load(Ordering::SeqCst) != 0 {
                break;
            }
        }
        let now = now_fn();
        // After a sleep this tick only restarts the clocks; the next one gives any launch the
        // sleep interrupted time to register before the orphan and reservation checks look.
        match forgive_sleep(state, now, std::mem::replace(&mut last_tick, now)) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => eprintln!("Team watchdog: {error}"),
        }
        if let Err(error) = stop_silent(state, now, &mut notify_team) {
            eprintln!("Team watchdog: {error}");
        }
        match reconcile(state, now, &mut notify_team) {
            Ok(true) => kick_scheduler(),
            Ok(false) => {}
            Err(error) => eprintln!("Team watchdog: {error}"),
        }
    }
}

pub(crate) fn watch(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        watch_loop(
            &state,
            &WATCHDOG_WAKE,
            storage::now,
            |team| emit(&app, team),
            // Kick the scheduler pump without signalling WATCHDOG_WAKE so a quiescent active
            // team does not bypass CHECK_EVERY and spin.
            || wake_scheduler(app.clone()),
        )
        .await;
    });
}

/// Time asleep is not silence: without this, opening the lid after 20 minutes would fail every live
/// turn and pause healthy models. Returns whether `now` is far enough past `last_tick` to count.
pub(super) fn forgive_sleep(state: &AppState, now: i64, last_tick: i64) -> Result<bool> {
    if now.saturating_sub(last_tick) <= SLEEP_GAP_MS {
        return Ok(false);
    }
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
    for agent in agents.values() {
        agent.last_event.store(now, Ordering::SeqCst);
    }
    Ok(true)
}

/// Stops every silent team turn and returns how many it stopped. The flag is saved
/// before the stop, so the completion settles the run as a timeout and not a user stop.
pub(super) fn stop_silent(
    state: &AppState,
    now: i64,
    notify: &mut impl FnMut(&TeamSnapshot),
) -> Result<usize> {
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
    let silent = agents
        .iter()
        .filter(|(_, agent)| {
            agent.silent_for(now) >= SILENCE_LIMIT_MS
                && !agent.stopped.load(Ordering::SeqCst)
                && !agent.has_pending_approvals()
        })
        .map(|(sid, _)| sid.clone())
        .collect::<Vec<_>>();
    if silent.is_empty() {
        return Ok(0);
    }
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let mut stopped = 0;
    for sid in silent {
        if store.session(&sid).is_ok_and(|task| task.status == "waiting") {
            continue;
        }
        // One unreadable team must not keep the others' silent turns running.
        let found = load(&store, &sid).and_then(|own| match own {
            Some(team) => Ok(Some((sid.clone(), team))),
            None => match parent_of(&store, &sid)? {
                Some(parent) => Ok(load(&store, &parent)?.map(|team| (parent, team))),
                None => Ok(None),
            },
        });
        let (parent, mut team) = match found {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("Team watchdog: {sid}: {error}");
                continue;
            }
        };
        if !active(&team.status) {
            continue;
        }
        if parent == sid {
            team.timed_out = true;
        } else if let Some(worker) = team
            .workers
            .iter_mut()
            .find(|w| w.session_id == sid && active(&w.status))
        {
            worker.timed_out = true;
        } else {
            continue;
        }
        if let Err(error) = save(&store, &mut team) {
            eprintln!("Team watchdog: {sid}: {error}");
            continue;
        }
        notify(&team);
        if let Some(agent) = agents.get(&sid) {
            let _ = agent.send(RunInput::Stop);
        }
        stopped += 1;
    }
    Ok(stopped)
}

/// Teams saved by older versions can be failed, paused or completed with workers still saved as
/// running: `reconcile` never looks at inactive teams, so this runs once at startup and settles
/// every active worker without a process in such a team as stopped. Returns how many it settled.
pub(super) fn settle_stale(state: &AppState, notify: &mut impl FnMut(&TeamSnapshot)) -> Result<usize> {
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let teams = {
        // A row that is not even JSON is listed too, so the load below reports it instead of the query failing.
        let mut query = store.db.prepare("SELECT session_id FROM architect_teams WHERE CASE WHEN json_valid(content) THEN json_extract(content,'$.status') NOT IN ('running','waiting') ELSE 1 END").map_err(|e| e.to_string())?;
        let rows = query.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(|e| e.to_string())?
    };
    let mut settled = 0;
    for sid in &teams {
        // This pass runs once: one unreadable team must not cost the others theirs.
        let mut team = match load(&store, sid) {
            Ok(Some(team)) => team,
            Ok(None) => continue,
            Err(error) => {
                eprintln!("Team watchdog: team {sid}: {error}");
                continue;
            }
        };
        let stale: Vec<usize> = team.workers.iter().enumerate().filter(|(_, w)| active(&w.status) && !agents.contains_key(&w.session_id)).map(|(i, _)| i).collect();
        if stale.is_empty() {
            continue;
        }
        let count = stale.len();
        for index in stale {
            let worker = &mut team.workers[index];
            worker.status = "stopped".into();
            worker.updated_at = storage::now();
        }
        if let Err(error) = save(&store, &mut team) {
            eprintln!("Team watchdog: team {sid}: {error}");
            continue;
        }
        settled += count;
        notify(&team);
    }
    Ok(settled)
}

/// Settles what no event will settle. Returns whether any team is active, so the caller runs the
/// scheduler too: one missed wake never strands a team. Lock order is registry, then store.
pub(super) fn reconcile(
    state: &AppState,
    now: i64,
    notify: &mut impl FnMut(&TeamSnapshot),
) -> Result<bool> {
    if state.shutdown.load(Ordering::SeqCst) != 0 {
        return Ok(false);
    }
    let teams = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        active_team_ids(&store)?
    };
    if teams.is_empty() || state.shutdown.load(Ordering::SeqCst) != 0 {
        return Ok(false);
    }
    let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
    if state.shutdown.load(Ordering::SeqCst) != 0 {
        return Ok(false);
    }
    for sid in &teams {
        if let Err(error) = reconcile_team(state, &agents, sid, now, notify) {
            eprintln!("Team watchdog: team {sid}: {error}");
        }
    }
    Ok(true)
}

fn reconcile_team(
    state: &AppState,
    agents: &std::collections::HashMap<String, crate::RunningAgent>,
    sid: &str,
    now: i64,
    notify: &mut impl FnMut(&TeamSnapshot),
) -> Result<()> {
    let team = load(&*state.store.lock().map_err(|e| e.to_string())?, sid)?.ok_or("Team unavailable.")?;
    if !active(&team.status) {
        return Ok(());
    }
    let orphans = team.workers.iter().filter(|w| {
        active(&w.status) && !agents.contains_key(&w.session_id) && now - w.updated_at >= ORPHAN_AFTER_MS
    });
    let admission = Admission { parent: team.session_id.clone(), generation: team.generation };
    for worker in orphans {
        // The same path as a failed run, so sub-workers settle and the lead is woken.
        completed_with_agents(state, agents, &worker.session_id, Some(&admission), false, false, Some(ORPHANED), notify);
    }
    release_reservation(state, agents, sid, now, notify)
}

/// A reserved lead turn with no agent lost its launch; without this its team would wait forever.
/// Saved teams are read again because settling an orphan above saves the team.
fn release_reservation(
    state: &AppState,
    agents: &std::collections::HashMap<String, crate::RunningAgent>,
    sid: &str,
    now: i64,
    notify: &mut impl FnMut(&TeamSnapshot),
) -> Result<()> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let mut team = load(&store, sid)?.ok_or("Team unavailable.")?;
    if agents.contains_key(sid) {
        return Ok(());
    }
    let Some(pending) = team.pending_turn.as_mut().filter(|pending| pending.reserved && now - pending.reserved_at >= ORPHAN_AFTER_MS) else {
        return Ok(());
    };
    pending.reserved = false;
    save(&store, &mut team)?;
    notify(&team);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_state() -> AppState {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        AppState {
            store: Arc::new(std::sync::Mutex::new(store)),
            agents: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            terminals: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            shutdown: std::sync::atomic::AtomicU8::new(0),
        }
    }

    #[test]
    fn active_team_query_uses_status_index_without_scanning_architect_teams() {
        let state = empty_state();
        {
            let store = state.store.lock().unwrap();
            let tx = store.db.unchecked_transaction().unwrap();
            for i in 0..5_000 {
                let sid = format!("inactive-{i}");
                store.save_team(&sid, r#"{"status":"completed","workers":[]}"#, "completed").unwrap();
            }
            tx.commit().unwrap();
            // Reject any per-call backfill attempt into architect_team_status.
            store.db.execute_batch(
                "CREATE TEMP TRIGGER forbid_runtime_backfill BEFORE INSERT ON main.architect_team_status
                 BEGIN SELECT RAISE(ABORT, 'active_team_ids must not run TEAM_STATUS_BACKFILL'); END;",
            ).unwrap();
            let mut plan_query = store.db.prepare(&format!("EXPLAIN QUERY PLAN {ACTIVE_TEAMS_SQL}")).unwrap();
            let plan = plan_query.query_map([], |r| r.get::<_, String>(3)).unwrap()
                .collect::<rusqlite::Result<Vec<_>>>().unwrap();
            assert!(plan.iter().any(|step| step.contains("architect_team_status_by_status")), "{plan:?}");
            assert!(!plan.iter().any(|step| step.contains("SCAN architect_teams")), "{plan:?}");

            assert!(active_team_ids(&store).unwrap().is_empty());
            let mut stmt = store.db.prepare(ACTIVE_TEAMS_SQL).unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap()
                .collect::<rusqlite::Result<Vec<_>>>().unwrap();
            assert!(rows.is_empty());
            let fullscan_steps = stmt.get_status(rusqlite::StatementStatus::FullscanStep);
            let vm_steps = stmt.get_status(rusqlite::StatementStatus::VmStep);
            assert_eq!(fullscan_steps, 0, "indexed status lookup must not full-scan");
            assert!(vm_steps < 200, "expected bounded VM steps for 5,000 inactive teams, got {vm_steps}");
        }
        assert!(!has_active_work(&state).unwrap());

        // Drop the test guard, save one active team, and verify the indexed path finds only it.
        {
            let store = state.store.lock().unwrap();
            store.db.execute_batch("DROP TRIGGER temp.forbid_runtime_backfill;").unwrap();
            store.save_team("active-1", r#"{"status":"waiting","workers":[]}"#, "waiting").unwrap();
            store.db.execute_batch(
                "CREATE TEMP TRIGGER forbid_runtime_backfill BEFORE INSERT ON main.architect_team_status
                 BEGIN SELECT RAISE(ABORT, 'active_team_ids must not run TEAM_STATUS_BACKFILL'); END;",
            ).unwrap();
            assert_eq!(active_team_ids(&store).unwrap(), ["active-1"]);
            let mut stmt = store.db.prepare(ACTIVE_TEAMS_SQL).unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap()
                .collect::<rusqlite::Result<Vec<_>>>().unwrap();
            assert_eq!(rows, [("active-1".into(), "waiting".into())]);
            let vm_steps = stmt.get_status(rusqlite::StatementStatus::VmStep);
            assert!(vm_steps < 200, "expected bounded VM steps with 1 active + 5,000 inactive teams, got {vm_steps}");
        }
        assert!(has_active_work(&state).unwrap());

        // Direct SQL INSERT/UPDATE on architect_teams (bypassing save_team) marks only that row
        // '__stale__' and active_team_ids()/has_active_work() discover & repair it in O(stale).
        {
            let store = state.store.lock().unwrap();
            store.db.execute_batch("DROP TRIGGER temp.forbid_runtime_backfill;").unwrap();
            store.save_team("active-1", r#"{"status":"completed","workers":[]}"#, "completed").unwrap();
            // Direct INSERT of an active team bypassing save_team.
            store.db.execute(
                "INSERT INTO architect_teams(session_id,content) VALUES('direct-active', '{\"status\":\"running\",\"workers\":[]}')",
                [],
            ).unwrap();
            // Direct UPDATE of an inactive team bypassing save_team.
            store.db.execute(
                "UPDATE architect_teams SET content='{\"status\":\"paused\",\"workers\":[]}' WHERE session_id='inactive-0'",
                [],
            ).unwrap();
            let stale_rows: Vec<String> = store.db
                .prepare("SELECT session_id FROM architect_team_status WHERE status='__stale__' ORDER BY session_id")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(stale_rows, ["direct-active", "inactive-0"]);
        }
        assert!(has_active_work(&state).unwrap());
        {
            let store = state.store.lock().unwrap();
            assert_eq!(active_team_ids(&store).unwrap(), ["direct-active"]);
            let remaining_stale: i64 = store.db
                .query_row("SELECT COUNT(*) FROM architect_team_status WHERE status='__stale__'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(remaining_stale, 0, "stale entries must be repaired in place");
            let repaired_inactive: String = store.db
                .query_row("SELECT status FROM architect_team_status WHERE session_id='inactive-0'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(repaired_inactive, "paused");
            let repaired_active: String = store.db
                .query_row("SELECT status FROM architect_team_status WHERE session_id='direct-active'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(repaired_active, "running");
        }
    }

    #[test]
    fn store_init_backfills_missing_status_and_reconcile_uses_status_table() {
        let dir = std::env::temp_dir().join(format!("pandacode-watchdog-init-{}", storage::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite");
        {
            let store = Store::open(&path).unwrap();
            store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            store.save_team("old-team", r#"{"status":"paused","workers":[]}"#, "paused").unwrap();
            // Simulate a database with missing status entries before reopen.
            store.db.execute("DELETE FROM architect_team_status WHERE session_id='old-team'", []).unwrap();
        }
        let store = Store::open(&path).unwrap();
        store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        let recovered: Option<String> = store.db.query_row(
            "SELECT status FROM architect_team_status WHERE session_id='old-team'",
            [],
            |r| r.get(0),
        ).optional().unwrap();
        assert_eq!(recovered.as_deref(), Some("paused"), "Store::open backfills missing team status once");

        let state = AppState {
            store: Arc::new(std::sync::Mutex::new(store)),
            agents: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            terminals: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            shutdown: std::sync::atomic::AtomicU8::new(0),
        };
        let now = storage::now();
        let config: TeamConfig = serde_json::from_value(json!({
            "workers": [],
            "maxParallel": 1,
            "maxRounds": 1,
            "maxAssignments": 1,
            "workspace": "shared",
            "summaryLimit": 100
        })).unwrap();
        let mut team = new_team("team-1".into(), config);
        team.status = "waiting".into();
        team.pending_turn = Some(PendingTurn {
            prompt: "Continue".into(),
            images: None,
            reserved: true,
            reserved_at: now - ORPHAN_AFTER_MS,
            kind: None,
        });
        save(&state.store.lock().unwrap(), &mut team).unwrap();
        assert!(has_active_work(&state).unwrap());

        let mut reconciled = Vec::new();
        assert!(reconcile(&state, now, &mut |team| reconciled.push(team.session_id.clone())).unwrap());
        assert_eq!(reconciled, [team.session_id.clone()]);
        let store = state.store.lock().unwrap();
        assert!(!load(&store, &team.session_id).unwrap().unwrap().pending_turn.unwrap().reserved);
        drop(store);
        drop(state);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_watchdog_checks_immediately_on_activation_and_keeps_its_cadence() {
        let state = empty_state();
        let base_now = 1_767_225_600_000_i64;
        let started = tokio::time::Instant::now();
        let virtual_now = || base_now + started.elapsed().as_millis() as i64;

        let config: TeamConfig = serde_json::from_value(json!({
            "workers": [],
            "maxParallel": 1,
            "maxRounds": 1,
            "maxAssignments": 1,
            "workspace": "shared",
            "summaryLimit": 100
        })).unwrap();
        let wake_signal = tokio::sync::Notify::new();
        let kicks = std::cell::Cell::new(0usize);
        let loop_fut = watch_loop(
            &state,
            &wake_signal,
            virtual_now,
            |_| {},
            // Mirrors production watch(): kicks scheduler pump without signalling wake_signal.
            || kicks.set(kicks.get() + 1),
        );
        tokio::pin!(loop_fut);

        // Initial poll sleeps CHECK_EVERY before first settle + reconcile.
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 0);

        tokio::time::advance(CHECK_EVERY).await;
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 0, "startup settles into an idle wait");

        {
            let store = state.store.lock().unwrap();
            let mut team = new_team("team-live".into(), config);
            team.status = "running".into();
            save(&store, &mut team).unwrap();
        }
        wake_signal.notify_one();
        let activated_at = tokio::time::Instant::now();
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 1, "activation runs one check before the clock advances");
        assert_eq!(tokio::time::Instant::now(), activated_at);

        // Must NOT self-rearm or spin before the next full CHECK_EVERY elapses.
        wake_signal.notify_one();
        wake_signal.notify_one();
        wake_signal.notify_one();
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 1, "active saves must not interrupt CHECK_EVERY");

        tokio::time::advance(CHECK_EVERY - std::time::Duration::from_secs(1)).await;
        wake_signal.notify_one();
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 1, "quiescent active team must stay asleep for the full CHECK_EVERY");

        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 2, "second tick runs after the second CHECK_EVERY");

        tokio::time::advance(CHECK_EVERY - std::time::Duration::from_secs(1)).await;
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 2, "must still respect CHECK_EVERY on subsequent ticks");

        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        assert!(futures_util::poll!(loop_fut.as_mut()).is_pending());
        assert_eq!(kicks.get(), 3, "third tick runs after the third CHECK_EVERY");

        // Shutdown wakes the loop immediately.
        state.shutdown.store(1, Ordering::SeqCst);
        wake_signal.notify_one();
        assert!(futures_util::poll!(loop_fut).is_ready());
    }

    #[test]
    fn has_active_work_tracks_active_teams() {
        let state = empty_state();
        assert!(!has_active_work(&state).unwrap(), "empty state has no active watchdog work");

        let config: TeamConfig = serde_json::from_value(json!({
            "workers": [],
            "maxParallel": 1,
            "maxRounds": 1,
            "maxAssignments": 1,
            "workspace": "shared",
            "summaryLimit": 100
        }))
        .unwrap();

        {
            let store = state.store.lock().unwrap();
            let mut team = new_team("team-1".into(), config);
            save(&store, &mut team).unwrap();
        }
        assert!(!has_active_work(&state).unwrap(), "status ready is idle");

        for status in ["paused", "completed", "failed"] {
            let store = state.store.lock().unwrap();
            let mut team = load(&store, "team-1").unwrap().unwrap();
            team.status = status.into();
            save(&store, &mut team).unwrap();
            drop(store);
            assert!(!has_active_work(&state).unwrap(), "status {status} is idle");
        }

        for status in ["running", "waiting"] {
            let store = state.store.lock().unwrap();
            let mut team = load(&store, "team-1").unwrap().unwrap();
            team.status = status.into();
            save(&store, &mut team).unwrap();
            drop(store);
            assert!(has_active_work(&state).unwrap(), "status {status} activates the watchdog");
        }
    }
}
