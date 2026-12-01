use super::*;

/// Round 12/13: `runScript.get` names the running script's terminal only to a device that
/// could stop it: the switch on and a Full grant.
#[test]
fn run_script_get_names_the_terminal_only_to_full_devices_with_the_switch_on() {
    assert!(shows_running_script(true, Some("full")));
    assert!(!shows_running_script(false, Some("full")), "switch off");
    assert!(!shows_running_script(true, Some("control")), "a Control grant cannot stop it");
    assert!(!shows_running_script(true, Some("view")));
    assert!(!shows_running_script(true, None));
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for RunScriptGet").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains("shows_running_script(ctx.full_access, super::super::grants::scope_name(ctx.app, ctx.from))"));
    assert!(body.contains("let running = if shows { super::terminal::running_run_script(&ctx.state(), &root).await? } else { None };"));
    assert!(body.contains(r#""running": running.map("#));
}

fn parse(name: &str, params: Value) -> Result<Box<dyn Run>> {
    (super::super::find(name).unwrap().parse)(&params)
}

#[test]
fn a_recipe_that_already_sent_a_step_reports_a_later_failure_as_partial() {
    assert_eq!(recipe_outcome(2, 1, None).unwrap(), json!({"sent": 2, "queued": 1}));
    assert_eq!(recipe_outcome(0, 0, Some("boom".into())).unwrap_err(), "boom", "nothing went: a plain error");
    let partial = recipe_outcome(1, 0, Some("boom".into())).unwrap();
    assert_eq!(partial, json!({"sent": 1, "queued": 0, "partialError": "boom"}), "remembered, so a retry does not resend step 1");
    assert_eq!(recipe_outcome(0, 2, Some("x".into())).unwrap()["partialError"], "x");
}

#[test]
fn scopes_match_what_each_method_does() {
    for method in METHODS {
        let expected = match method.name {
            "recipes.run" | "localServers.list" => Access::Control,
            // Repo commands without approval, and skills for every project: like runScript.start.
            "checks.run" | "skills.activate" | "runScript.start" | "runScript.stop" => Access::Full,
            _ => Access::View,
        };
        assert_eq!(method.access, expected, "{}", method.name);
        assert_eq!(method.read_only, expected == Access::View || method.name == "localServers.list", "{}", method.name);
    }
}

#[test]
fn run_script_start_needs_full_access_for_remote_tasks() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for RunScriptStart").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let gate = body.find("require_full_access_to(ctx.full_access, ").expect("runScript.start checks Full access");
    assert!(gate < body.find("start_run_script_terminal").unwrap(), "checked before the script starts");
    assert!(super::super::terminal::require_full_access(false).is_err());
}

/// Round 11: stopping a run script needs Full and the switch, and closes only a `script`
/// terminal through the terminal methods' close path.
#[test]
fn run_script_stop_needs_the_switch_and_only_closes_run_scripts() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for RunScriptStop").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let gate = body.find("require_full_access_to(ctx.full_access, ").expect("runScript.stop checks Full access");
    assert!(gate < body.find("close_run_script").unwrap());
    assert!(super::super::SWITCH_METHODS.contains(&"runScript.stop"));
    assert_eq!(super::super::lane_for("runScript.stop"), None);
    let terminal = include_str!("terminal.rs");
    let close = &terminal[terminal.find("pub(super) async fn close_run_script").unwrap()..];
    let close = &close[..close.find("\n}\n").unwrap()];
    assert!(close.find("is_run_script(&info) || visible(state, info)").unwrap() < close.find("crate::terminal::close(").unwrap());
    assert_eq!(format!("{:?}", (super::super::find("runScript.stop").unwrap().parse)(&json!({"terminalId": "t1"})).unwrap()), r#"RunScriptStop { terminal_id: "t1" }"#);
    assert!(parse("runScript.stop", json!({})).is_err());
}

#[test]
fn checks_run_needs_full_access_for_remote_tasks() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for ChecksRun").unwrap()..source.find("// ---- recipes.list").unwrap()];
    let gate = body.find("require_full_access_to(ctx.full_access, ").expect("checks.run checks Full access");
    assert!(gate < body.find("crate::checks::turn_report").unwrap(), "the gate comes before the checks run");
    assert_eq!(super::super::find("checks.run").unwrap().access, Access::Full);
}

#[test]
fn checks_run_waits_for_the_session_exit_before_running_checks() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for ChecksRun").unwrap()..source.find("// ---- recipes.list").unwrap()];
    let gate = body.find("require_full_access_to(ctx.full_access, ").unwrap();
    let prepare = body.find("prepare_task_checkout_for_checks(&ctx.state(), &self.session_id, workspace_session_from)").unwrap();
    let check = body.find("crate::checks::turn_report_after_exit_guarded(").unwrap();
    assert!(gate < prepare && prepare < check, "access precedes checkout preparation and checks");
    assert!(!body.contains("crate::checks::turn_report("));
}

#[test]
fn skills_activate_needs_full_access_for_remote_tasks() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for SkillsActivate").unwrap()..source.find("// ---- runScript.get").unwrap()];
    let gate = body.find("require_full_access_to(ctx.full_access, CHANGE_SKILLS)").expect("skills.activate checks the switch");
    assert!(gate < body.find("crate::skills::library").unwrap(), "the gate comes before the library changes");
    assert!(super::super::SWITCH_METHODS.contains(&"skills.activate"));
    assert_eq!(super::super::terminal::require_full_access_to(false, CHANGE_SKILLS).unwrap_err(), "Turn on Full access for remote tasks on this computer to change skills.");
}

#[test]
fn recipes_run_sends_under_the_task_lock_and_takes_a_send_id() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("async fn run_recipe").unwrap()..source.find("// ---- skills.list").unwrap()];
    let lock = body.find("task_send_lock(&session_id)").expect("recipes.run takes the task's send lock");
    assert!(lock < body.find("let busy").unwrap(), "before the busy check");
    let call = parse("recipes.run", json!({"sessionId": "s", "name": "ship-it", "sendId": "abc-1"})).unwrap();
    assert!(format!("{call:?}").contains("send_id: Some(\"abc-1\")"));
    assert!(parse("recipes.run", json!({"sessionId": "s", "name": "ship-it", "sendId": "bad id"})).is_err());
}

#[test]
fn task_methods_need_a_valid_session() {
    for name in ["progress.list", "checks.plan", "checks.run"] {
        assert!(parse(name, json!({})).is_err(), "{name}");
        assert!(parse(name, json!({"sessionId": "bad id"})).is_err(), "{name}");
        assert!(parse(name, json!({"sessionId": "s1"})).is_ok(), "{name}");
    }
    assert!(parse("progress.thumb", json!({"sessionId": "s1"})).is_err(), "needs an id");
    assert!(parse("progress.media", json!({"sessionId": "s1", "id": "a", "offset": 4})).is_ok());
    assert!(parse("progress.media", json!({"sessionId": "s1", "id": "a", "offset": "4"})).is_err());
}

#[test]
fn recipe_names_follow_the_desktop_rules() {
    assert!(parse("recipes.run", json!({"sessionId": "s", "name": "ship-it"})).is_ok());
    for name in ["../x", "Ship", "", "a b"] {
        assert!(parse("recipes.run", json!({"sessionId": "s", "name": name})).is_err(), "{name}");
    }
    assert!(parse("recipes.list", json!({})).is_err(), "needs a project or task");
    assert!(parse("recipes.list", json!({"projectId": "p"})).is_ok());
}

#[test]
fn skills_list_sends_no_local_paths() {
    let home = Some("/Users/me");
    assert_eq!(shown_path("/Users/me/code/app", home), "~/code/app");
    assert_eq!(shown_path("/Users/me", Some("/Users/me/")), "~");
    assert_eq!(shown_path("/Users/meadow/app", home), "app", "not below home");
    assert_eq!(shown_path("/opt/skills/house", home), "house");
    assert_eq!(shown_path("/opt/skills/house", None), "house");
    let folder = crate::skills::Source { kind: "folder".into(), location: "/srv/x/rules".into(), git_ref: None, commit: None };
    assert_eq!(shown_source(&folder, home), "rules");
    let github = crate::skills::Source { kind: "github".into(), location: "acme/skills/deploy".into(), git_ref: None, commit: None };
    assert_eq!(shown_source(&github, home), "acme/skills/deploy");
    let source = include_str!("tools.rs");
    let code = &source[source.find("// ---- skills.list").unwrap()..source.find("struct SkillsActivate").unwrap()];
    assert!(!code.contains("\"source\": meta.source.location"));
    assert!(!code.contains("\"project\": matrix[\"project\"]"));
    // Round 24: each cell's surface too.
    assert!(!code.contains("\"cells\": row[\"cells\"]"));
    let cells = json!([
        {"id": "a", "scope": "user", "status": "active", "surface": "/Users/me/.claude/skills/a"},
        {"id": "a", "scope": "project", "status": "off", "surface": "/srv/work/app/CLAUDE.md"},
        {"id": "b", "scope": "user", "status": "prompt", "surface": "prompt"},
    ]);
    let shown = shown_cells(&cells, home);
    let surfaces: Vec<&str> = shown.as_array().unwrap().iter().map(|cell| cell["surface"].as_str().unwrap()).collect();
    assert_eq!(surfaces, ["~/.claude/skills/a", "CLAUDE.md", "prompt"]);
    assert_eq!(shown[0]["status"], "active", "other fields are kept");
    assert!(!shown.to_string().contains("/srv/") && !shown.to_string().contains("/Users/"));
}

#[test]
fn skills_activation_is_validated() {
    let ok = json!({"id": "abc", "harness": "claude", "scope": "user", "active": true});
    assert!(parse("skills.activate", ok.clone()).is_ok());
    assert!(parse("skills.activate", json!({"id": "abc", "harness": "claude", "scope": "project", "active": true})).is_err(), "project scope needs a project");
    assert!(parse("skills.activate", json!({"id": "abc", "harness": "claude", "scope": "project", "projectId": "p", "active": false})).is_ok());
    assert!(parse("skills.activate", json!({"id": "abc", "harness": "claude", "scope": "global", "active": true})).is_err());
    assert!(parse("skills.activate", json!({"id": "abc", "scope": "user", "active": true})).is_err());
    assert!(parse("skills.activate", json!({"id": "abc", "harness": "claude", "scope": "user"})).is_err());
    assert!(parse("skills.list", json!({})).is_ok(), "user-level list needs no project");
}

/// Round 12: `recipes.plan` is View and `recipes.run` checks the mode, so neither may start
/// slash-command discovery (the harness, inside the project) without the composer's gate.
#[test]
fn recipes_never_start_discovery_without_the_gate() {
    let source = include_str!("tools.rs");
    let plan = &source[source.find("async fn plan_for").unwrap()..];
    let plan = &plan[..plan.find("\n}\n").unwrap()];
    assert!(plan.contains("super::composer::task_catalog(ctx, session_id, &task.mode)"));
    let run = &source[source.find("async fn run_recipe").unwrap()..];
    assert!(run.find("allow_task_mode(&mode, None, ctx.full_access)?").unwrap() < run.find("plan_for(").unwrap(), "the mode check comes before the dry run");
}

#[test]
fn run_script_needs_a_target() {
    assert!(parse("runScript.start", json!({})).is_err());
    assert!(parse("runScript.get", json!({"projectId": "p"})).is_ok());
    assert!(parse("localServers.list", json!({})).is_ok());
}

#[test]
fn fit_drops_tail_entries_past_the_budget() {
    let mut list: Vec<Value> = (0..400).map(|i| json!({"i": i, "pad": "x".repeat(1000)})).collect();
    assert!(fit(&mut list, "items"));
    assert!(json!({"items": list}).to_string().len() <= PAGE_BUDGET);
    let mut small = vec![json!(1)];
    assert!(!fit(&mut small, "items"));
}

#[test]
fn checks_run_guards_sibling_agents_and_pending_exits_in_the_checkout() {
    let source = include_str!("tools.rs");
    let body = &source[source.find("impl Run for ChecksRun").unwrap()..source.find("// ---- recipes.list").unwrap()];
    let prepare = body
        .find("let (root, reservation) = prepare_task_checkout_for_checks(")
        .expect("checks.run uses the revalidated checkout and its reservation");
    let check = body.find("Ok(crate::checks::turn_report_after_exit_guarded(&self.session_id, root, reservation).await)").unwrap();
    assert!(prepare < check);
}

#[tokio::test]
async fn prepare_checkout_for_checks_refuses_active_sibling_and_waits_for_pending_exits() {
    let dir = std::env::temp_dir().join(format!("pandacode-tools-checks-{}", uuid::Uuid::new_v4().simple()));
    let root = dir.join("repo");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
    let project = store.add_project(&root).unwrap();
    let other_project = store.add_project(&elsewhere).unwrap();
    let first = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let sibling = store.create_session(&project.id, "claude", "default", "full").unwrap();
    let unrelated = store.create_session(&other_project.id, "claude", "default", "full").unwrap();
    let state = std::sync::Arc::new(crate::AppState {
        store: std::sync::Arc::new(std::sync::Mutex::new(store)),
        agents: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        terminals: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        shutdown: std::sync::atomic::AtomicU8::new(0),
    });

    // Active unrelated agent does not refuse.
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(
        unrelated.id.clone(),
        crate::RunningAgent::new(tx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))),
    );
    let reservation = crate::checkout_busy::prepare_checkout_for_checks(&state, &first.id, &root).await.unwrap();
    drop(reservation);
    state.agents.lock().unwrap().remove(&unrelated.id);

    // Active sibling in the same checkout refuses immediately.
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(
        sibling.id.clone(),
        crate::RunningAgent::new(tx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))),
    );
    assert!(crate::checkout_busy::prepare_checkout_for_checks(&state, &first.id, &root).await.is_err());
    state.agents.lock().unwrap().remove(&sibling.id);

    // Sibling pending exit (matched only via persisted task root, cwd: None) is awaited.
    let hold_sibling = crate::providers::hold_exit_for_test(&sibling.id);
    let waiting = tokio::spawn({
        let state = state.clone();
        let sid = first.id.clone();
        let root = root.clone();
        async move { crate::checkout_busy::prepare_checkout_for_checks(&state, &sid, &root).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(!waiting.is_finished(), "must wait for sibling pending exit in the same checkout");
    drop(hold_sibling);
    let reservation = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
        .await
        .expect("should finish once sibling exit clears")
        .unwrap()
        .unwrap();
    drop(reservation);

    // Unpersisted worker/spare pending exit with matching cwd is also awaited, and a sibling
    // starting during the wait causes refusal afterward.
    let eph = format!("tools-checks-eph-{}", uuid::Uuid::new_v4().simple());
    let hold_eph = crate::providers::hold_exit_in_cwd_for_test(&eph, root.join("."));
    let waiting = tokio::spawn({
        let state = state.clone();
        let sid = first.id.clone();
        let root = root.clone();
        async move { crate::checkout_busy::prepare_checkout_for_checks(&state, &sid, &root).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(!waiting.is_finished(), "must wait for unpersisted cwd pending exit");
    let (tx, _rx) = crate::unbounded_channel();
    state.agents.lock().unwrap().insert(
        sibling.id.clone(),
        crate::RunningAgent::new(tx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))),
    );
    drop(hold_eph);
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
        .await
        .expect("should complete after exit clears")
        .unwrap();
    assert!(outcome.is_err(), "sibling started during wait must refuse checks");
    state.agents.lock().unwrap().remove(&sibling.id);

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn prepare_checkout_for_checks_excludes_overlapping_work_until_released() {
    use crate::checkout_busy::{any_checkout_reserved, checkout_reserved, reserve_idle_checkouts};
    use std::{
        path::Path,
        sync::{Arc, Mutex},
        time::Duration,
    };

    let root = std::env::temp_dir().join(format!("pandacode-tools-reserved-{}", uuid::Uuid::new_v4()));
    let subfolder = root.join("src");
    let sid = format!("tools-reserved-{}", uuid::Uuid::new_v4());
    let state = crate::AppState {
        store: Arc::new(Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap())),
        agents: Default::default(),
        terminals: Default::default(),
        shutdown: Default::default(),
    };
    let existing = reserve_idle_checkouts(&state, vec![root.clone()], "busy").await.unwrap();
    let pending = crate::providers::hold_exit_for_test(&sid);
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        crate::checkout_busy::prepare_checkout_for_checks(&state, &sid, &root),
    )
    .await
    .expect("an existing reservation must refuse the check before waiting for exit");
    assert_eq!(outcome.err().as_deref(), Some("Wait for the agent to finish first."));
    drop(pending);
    drop(existing);

    let reservation = crate::checkout_busy::prepare_checkout_for_checks(&state, &sid, &root).await.unwrap();
    assert!(checkout_reserved(&state.agents, &subfolder));
    assert!(any_checkout_reserved(&subfolder));
    assert!(reserve_idle_checkouts(&state, vec![subfolder.clone()], "busy").await.is_err());
    drop(reservation);

    assert!(!checkout_reserved(&state.agents, &subfolder));
    assert!(!any_checkout_reserved(&subfolder));
    assert!(reserve_idle_checkouts(&state, vec![subfolder], "busy").await.is_ok());
}
