//! Team turn briefs: their size budget, roster deltas, routing notes and skills clauses, plus
//! the per-worker tool trim and the lead's warm spare on a UI stop.
use super::*;

#[test]
fn team_turn_overhead_stays_within_budget() {
    // What a harness receives (mcp_host sends name, description and inputSchema).
    let size = |tools: Vec<Value>| serde_json::to_string(&tools.iter().map(|t| json!({"name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]})).collect::<Vec<_>>()).unwrap().len();
    let architect = size([catalog(), coordination::tools(false)].concat());
    let worker = size([sub_worker_catalog(), coordination::tools(true)].concat());
    let (state, sid) = state_fixture();
    state.store.lock().unwrap().db.execute("UPDATE sessions SET resume_id='native-1' WHERE id=?1", [&sid]).unwrap();
    let parent = objective_turn(&state, &sid);
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.objective = "Build the parser and its tests. ".repeat(256);
        save(&store, &mut team).unwrap();
    }
    let batch: Vec<_> = ["a", "b", "c", "d"].map(|k| assignment(k, "fast", &format!("src/{k}"))).into();
    call(&state, &sid, "pandacode_dispatch_workers", json!({"assignments":batch})).unwrap();
    finish(&state, &parent, "Waiting for workers.", true);
    // The fixture runs three at once; the fourth starts when one settles.
    let mut done = 0;
    while done < 4 {
        let (run, _rx) = claim(&state, next_action_state(&state, &mut |_| {}).unwrap().unwrap());
        finish(&state, &run, "Done; tests pass.", true);
        done += 1;
    }
    let (review, _r) = claim(&state, next_action_state(&state, &mut |_| {}).unwrap().unwrap());
    let review = review.config.prompt;
    // Before catalog version 8: architect tools 8,807 B, worker tools 8,482 B, this review 9,530 B.
    println!("team turn overhead: architect tools {architect} B, worker tools {worker} B, 4-worker review prompt {} B", review.len());
    // Catalog 9 added a one-line typed tokenSaver schema on dispatch, follow-up and sub_workers
    // (measured 4,246 B / 3,072 B against 4,200 / 3,000 before); its guidance rides the lead
    // rules only while packs are on. Catalog versions 10 to 13 (main's Council lens, reasoning
    // effort and app tools) brought them to 4,359 B / 3,170 B.
    assert!(architect <= 4365, "architect tools {architect} B");
    assert!(worker <= 3175, "worker tools {worker} B");
    assert!(review.starts_with("PandaCode architect mode continues"), "{review}");
    assert!(review.contains("objective unchanged") && review.len() < 4500, "{review}");
}
#[test]
fn a_fresh_architect_conversation_gets_the_whole_objective_again() {
    let (state, sid) = state_fixture();
    let parent = objective_turn(&state, &sid);
    let objective = format!("{} END", "Build the parser and its tests. ".repeat(64));
    {
        let store = state.store.lock().unwrap();
        let mut team = load(&store, &sid).unwrap().unwrap();
        team.objective = objective.clone();
        save(&store, &mut team).unwrap();
    }
    call(&state, &sid, "pandacode_dispatch_workers", json!({"assignments":[assignment("a","fast","src/a")]})).unwrap();
    let (run, _r) = claim(&state, next_action_state(&state, &mut |_| {}).unwrap().unwrap());
    finish(&state, &parent, "Waiting.", true);
    finish(&state, &run, "Done.", true);
    // No resume ID: the harness starts a new conversation, which has never seen the objective.
    let (review, _r) = claim(&state, next_action_state(&state, &mut |_| {}).unwrap().unwrap());
    assert!(review.config.prompt.contains(&objective));
    assert!(!review.config.prompt.contains("objective unchanged"));
}
#[test]
fn only_team_workers_get_a_tool_trim_and_read_only_ones_lose_edits() {
    let (store, mut team) = fixture();
    team.workers = vec![worker("writer", "running", &["src"], &[]), worker("reader", "running", &[], &[])];
    team.workers[1].read_only = true;
    save(&store, &mut team).unwrap();
    let admission = Admission { parent: team.session_id.clone(), generation: 1 };
    let trim = |sid: &str, admission: Option<&Admission>| worker_trim(&store, sid, admission, false, true).unwrap();
    // A plain task and the lead launch untrimmed.
    assert_eq!(trim(&team.session_id, None), None);
    assert_eq!(trim(&team.session_id, Some(&admission)), None);
    let writer = crate::providers::WorkerTrim { read_only: false, skills: false, trim: true };
    assert_eq!(trim("task-writer", Some(&admission)), Some(writer));
    assert_eq!(trim("task-reader", Some(&admission)), Some(crate::providers::WorkerTrim { read_only: true, ..writer }));
    // Skills follow the setting the launch passes in; the lead never gets a trim either way.
    let skilled = |sid: &str, admission: Option<&Admission>| worker_trim(&store, sid, admission, true, true).unwrap();
    // The trim setting off keeps the flag false; read-only and skills still follow.
    let untrimmed = worker_trim(&store, "task-reader", Some(&admission), true, false).unwrap();
    assert_eq!(untrimmed, Some(crate::providers::WorkerTrim { read_only: true, skills: true, trim: false }));
    assert_eq!(skilled("task-writer", Some(&admission)), Some(crate::providers::WorkerTrim { skills: true, ..writer }));
    assert_eq!(skilled("task-reader", Some(&admission)), Some(crate::providers::WorkerTrim { read_only: true, skills: true, trim: true }));
    assert_eq!(skilled(&team.session_id, Some(&admission)), None);
}

#[test]
fn a_ui_stop_or_pause_discards_the_leads_warm_spare() {
    for action in ["pause", "stop"] {
        let (state, sid) = state_fixture();
        // `discard` forgets the lead's launch number, so a spare (or one still starting) is dropped.
        crate::providers::warm_launched(&sid);
        let before = crate::providers::warm_epoch(&sid);
        control_state(&state, &sid, action).unwrap();
        assert_ne!(crate::providers::warm_epoch(&sid), before, "{action}");
    }
}

#[test]
fn a_paused_model_is_the_roster_delta_line_only() {
    let (state, sid, admission) = resumed_lead();
    let store = state.store.lock().unwrap();
    let mut team = load(&store, &sid).unwrap().unwrap();
    team.config.workers.push(profile("flaky", "codex", "pause-delta-model", "Flaky"));
    save(&store, &mut team).unwrap();
    clean_turn(&store, &sid, "Build the parser", &admission);
    crate::model_health::record_failure("codex", "pause-delta-model", "unavailable");
    let delta = prompt(&store, &sid, "Next", Some(&admission));
    crate::model_health::record_success("codex", "pause-delta-model");
    let delta = delta.unwrap();
    assert!(delta.starts_with("PandaCode architect mode continues"), "{delta}");
    assert!(!delta.contains(FULL_RULES) && delta.contains("Team roster update"), "{delta}");
    assert!(!delta.contains("pause-delta-model"), "the paused model left the roster: {delta}");
}

#[test]
fn a_roster_delta_counts_as_seen_only_after_a_clean_end() {
    let (state, sid, admission) = resumed_lead();
    let store = state.store.lock().unwrap();
    let mut team = load(&store, &sid).unwrap().unwrap();
    team.config.workers.push(profile("flaky", "codex", "pause-retry-model", "Flaky"));
    save(&store, &mut team).unwrap();
    prompt(&store, &sid, "Build the parser", Some(&admission)).unwrap();
    coordination::brief_accepted(&store, &admission.parent, &sid).unwrap();
    crate::model_health::record_failure("codex", "pause-retry-model", "unavailable");
    let turns = (|| -> Result<[String; 3]> {
        let failed = prompt(&store, &sid, "Next", Some(&admission))?;
        coordination::brief_refused(&admission.parent, &sid);
        let retried = prompt(&store, &sid, "Again", Some(&admission))?;
        coordination::brief_accepted(&store, &admission.parent, &sid)?;
        let after = prompt(&store, &sid, "Then", Some(&admission))?;
        coordination::brief_accepted(&store, &admission.parent, &sid)?;
        Ok([failed, retried, after])
    })();
    crate::model_health::record_success("codex", "pause-retry-model");
    let [failed, retried, after] = turns.unwrap();
    assert!(failed.contains("Team roster update"), "{failed}");
    assert!(retried.contains("Team roster update"), "a failed or stopped turn sends the delta again: {retried}");
    assert!(!after.contains("Team roster update") && !after.contains(FULL_RULES), "a clean end records it: {after}");
}

#[test]
fn the_routing_note_counts_with_the_roster_so_a_pause_is_a_delta() {
    let (store, team) = fixture();
    let sid = team.session_id.clone();
    let five = lead_rules_with(&store, &team, &sid, " Router first: 5 rated models.").unwrap();
    let four = lead_rules_with(&store, &team, &sid, " Router first: 4 rated models.").unwrap();
    assert!(five.roster_text().ends_with("Router first: 5 rated models."), "{}", five.roster_text());
    assert!(five.text.contains(five.roster_text()) && five.roster_text().starts_with('['));
    assert!(briefing::roster_only_change(five.fingerprint(), four.fingerprint()));
    let line = coordination::roster_delta(&four, five.fingerprint());
    assert!(line.starts_with("Team roster update") && line.ends_with("Router first: 4 rated models."), "{line}");
    // Rewording outside the roster is new rules, never a silent delta.
    let mut reworded = four.clone();
    reworded.text = reworded.text.replacen("PandaCode architect mode.", "PandaCode architect mode!", 1);
    assert!(!briefing::roster_only_change(four.fingerprint(), reworded.fingerprint()));
    assert_eq!(coordination::roster_delta(&reworded, four.fingerprint()), "");
}

/// Launch-brief note blocks measured by `documented_brief_sizes`.
const FIT_NOTES: usize = 2901;
const OVER_NOTES: usize = 3916;

/// The byte figures docs/worker-tokens.md quotes, measured on these fixtures (within 5%).
/// Run with `--nocapture` to print them.
#[test]
fn documented_brief_sizes() {
    // Roster change: the full rules turn it would have been, against the delta turn.
    let (state, sid, admission) = resumed_lead();
    let store = state.store.lock().unwrap();
    let launch = clean_turn(&store, &sid, "Build the parser", &admission).len();
    let mut team = load(&store, &sid).unwrap().unwrap();
    team.config.workers.push(WorkerProfile { id: "extra".into(), name: "Extra worker".into(), provider: "codex".into(), model: "gpt-extra".into(), reasoning_effort: None });
    save(&store, &mut team).unwrap();
    let full = rules(&store, &team, &sid, true).unwrap().text.len() + "\n\nNext".len();
    let delta = clean_turn(&store, &sid, "Next", &admission).len();
    println!("roster-change turn: {full} B full rules (launch brief {launch} B) -> {delta} B delta");
    drop(store);
    // Periodic refresh: the full brief it was before, against the refresh with and without the identity block.
    let (state, sid, admission) = resumed_lead();
    let store = state.store.lock().unwrap();
    coordination::notes::ensure(&store).unwrap();
    coordination::notes::tool(&store, &sid, "w1", json!({"action":"set","key":"api","value":"Parser API is parse(text)"})).unwrap();
    store.db.execute("INSERT INTO architect_messages(parent_session_id,sender,recipient,request_key,content,created_at) VALUES(?1,'w1','architect','k','Renderer API is ready',1)", [&sid]).unwrap();
    let first = clean_turn(&store, &sid, "Build the parser", &admission);
    let (turn, refresh) = (0..16).map(|n| (n, clean_turn(&store, &sid, &format!("Turn {n}"), &admission))).find(|(_, text)| text.contains(FULL_RULES)).unwrap();
    let before = first.len() - "Build the parser".len() + format!("Turn {turn}").len();
    let identity = refresh[refresh.find(REFRESH_IDENTITY).unwrap()..].split("\n\n").next().unwrap().len();
    let without = refresh.len() - identity - 2;
    println!("periodic refresh: {before} B full brief -> {without} B rules only, {} B with the {identity} B identity block", refresh.len());
    let near = |measured: usize, documented: usize| measured.abs_diff(documented) * 20 <= documented;
    // docs' 2,623 B is the launch brief; a rules-only resend (the honest counterfactual) is smaller.
    assert!(near(launch, 2623) && near(full, 2221) && near(delta, 778), "roster change {launch}/{full} -> {delta}");
    assert!(near(before, 2765) && near(without, 2124), "refresh {before} -> {without}");
    assert!(refresh.len() < before, "the refresh with its identity block still saves bytes");
    // Launch brief notes: nine 300 B values all fit in full; 21 notes overflow to previews and a count.
    let notes_block = |count: usize| {
        let (store, team) = fixture();
        coordination::notes::ensure(&store).unwrap();
        for i in 0..count {
            coordination::notes::tool(&store, &team.session_id, "w1", json!({"action":"set","key":format!("fact-{i}"),"value":"x".repeat(300)})).unwrap();
        }
        let brief = coordination::context(&store, &team, &coordination::Actor::Architect, 0, true).unwrap().0;
        let notes = brief[brief.find("Team notes").unwrap()..].split("\n\n").next().unwrap().to_owned();
        (brief.len(), notes)
    };
    let (fit_brief, fit) = notes_block(9);
    let (over_brief, over) = notes_block(21);
    println!("launch notes: 9 fitting notes {} B (coordination block {fit_brief} B); 21 notes {} B (block {over_brief} B): {}", fit.len(), over.len(), over.lines().next().unwrap());
    assert!(!fit.contains("cut to previews") && fit.matches("- fact-").count() == 9, "{fit}");
    assert!(over.contains("21 in all; 5 cut to previews") && over.contains("7 more notes"), "{over}");
    assert!(near(fit.len(), FIT_NOTES) && near(over.len(), OVER_NOTES), "launch notes {} / {}", fit.len(), over.len());
}

#[test]
fn only_workers_whose_harness_denies_skill_hear_about_it() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let lead = store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
    let mut team = new_team(lead.clone(), TeamConfig { auto: false, roster_only: false, name: None, workers: vec![], catalog: vec![], max_parallel: 3, max_rounds: 5, max_assignments: 10, workspace: "shared".into(), summary_limit: 2000, lead_guidance: None, council: None });
    let mut sids = vec![];
    for (id, provider) in [("c", "claude"), ("x", "codex"), ("a", "alibaba")] {
        let sid = store.create_session(&project.id, provider, "default", "ask").unwrap().id;
        team.workers.push(Worker { session_id: sid.clone(), provider: provider.into(), ..worker(id, "running", &["src"], &[]) });
        sids.push(sid);
    }
    let clause = worker_skills_clause(false);
    let text = |sid: &str, skills: bool| rules(&store, &team, sid, skills).unwrap().text;
    assert!(text(&sids[0], false).contains(clause), "claude + off");
    assert!(!text(&sids[0], true).contains("Skill"), "claude + on");
    assert!(!text(&sids[1], false).contains("Skill"), "codex + off");
    assert!(!text(&sids[1], true).contains("Skill"), "codex + on");
    assert!(text(&sids[2], false).contains(clause), "alibaba + off");
    assert!(!text(&sids[2], true).contains("Skill"), "alibaba + on");
    // The lead is the one told not to ask for skills, only while the setting is off.
    let lead_off = rules(&store, &team, &lead, false).unwrap();
    let expected = " Workers on claude, glm, mimo or alibaba have no Skill tool: do not ask them to use skills.";
    assert_eq!(lead_skills_clause(false), expected);
    assert_eq!(lead_skills_clause(true), "");
    assert!(lead_off.text.ends_with(expected));
    assert!(!rules(&store, &team, &lead, true).unwrap().text.contains("Skill"));
    let roster = lead_off.roster.unwrap();
    assert!(lead_off.text[roster].starts_with('['), "the roster range still points at the roster");
}
