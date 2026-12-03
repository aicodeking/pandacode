use super::*;

fn ranked_tool(name: &str, uses: u64, last: i64) -> (Tool, Stats, Scope) {
    let mut found = Tool { name: name.into(), when: "w".repeat(80), ..tool("x-placeholder", "true") };
    found.params = vec![param("a", true), param("b", false)];
    (found, Stats { uses, last_used_at: Some(last), ..Stats::default() }, Scope::Project)
}

#[test]
fn the_catalog_is_listed_by_name_and_capped() {
    let text = catalog_text(vec![ranked_tool("rare", 1, 50), ranked_tool("often", 9, 1), ranked_tool("recent", 1, 60)]);
    let order: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix("- ")).map(|line| line.split('(').next().unwrap()).collect();
    assert_eq!(order, ["often", "rare", "recent"]);
    // More use does not move a line, so the description stays the same from run to run.
    assert_eq!(text, catalog_text(vec![ranked_tool("rare", 7, 90), ranked_tool("often", 9, 1), ranked_tool("recent", 1, 60)]));
    assert!(text.contains("often(a, b?) — www"));
    let many: Vec<_> = (0..40).map(|i| ranked_tool(&format!("tool-{i:02}"), i, 0)).collect();
    let capped = catalog_text(many);
    assert!(capped.len() <= CATALOG_BYTES && capped.lines().count() > 10, "{}", capped.len());
    assert!(!capped.contains("tool-14("), "only the 25 most used are listed");
    let mut off = ranked_tool("off", 99, 0);
    off.0.disabled = true;
    assert!(catalog_text(vec![off]).is_empty());
}

#[test]
fn plan_mode_offers_only_the_list_and_run_needs_approval() {
    let names = |plan| specs(plan).iter().map(|spec| spec["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names(true), [TOOL_LIST]);
    assert_eq!(names(false), [TOOL_LIST, TOOL_SAVE, TOOL_RUN]);
    let (base, root) = (temp(), temp());
    test_save(&base.0, "p1", "build-app", "true");
    let full = host(None, ctx(&base, &root, "s"), Arc::default(), false);
    assert!(full.approval_tools.contains(TOOL_RUN) && full.approval_tools.len() == 1);
    let plan = host(None, ctx(&base, &root, "s"), Arc::default(), true);
    assert!(plan.approval_tools.is_empty());
    let refused = tauri::async_runtime::block_on((plan.handler)(TOOL_SAVE.into(), json!({})));
    assert_eq!(refused.unwrap_err(), "Unknown PandaCode tool.");
    assert!(!auto_allowed(TOOL_RUN) && auto_allowed(TOOL_SAVE) && auto_allowed(TOOL_LIST));
    assert!(!offered(true) && offered(false), "cloud agents get nothing");
}

/// A Codex task in `/plan` with Full access: its `mode` stays `full`, so the host must be built
/// with the effective mode (`lib.rs` passes `effective_mode(&config)`), or the Plan turn would
/// save and run project tools unasked.
#[test]
fn a_codex_plan_collaboration_turn_with_full_access_gets_the_plan_tools() {
    let (base, root) = (temp(), temp());
    test_save(&base.0, "p1", "build-app", "true");
    let mut config = crate::providers::tests::config("codex");
    config.mode = "full".into();
    config.codex_settings = Some(json!({"collaborationMode":{"mode":"plan"}}));
    let mode = crate::providers::host_tools::effective_mode(&config);
    assert_eq!(mode, "plan");
    let tools = test_host(base.0.clone(), "p1", root.0.clone(), "s", mode);
    let listed: Vec<&str> = tools.tools.iter().filter_map(|spec| spec["name"].as_str()).collect();
    assert_eq!(listed, [TOOL_LIST]);
    assert!(!tools.approval_tools.contains(TOOL_RUN));
    let call = |tools: &crate::providers::ToolHost, name: &str, args: Value| tauri::async_runtime::block_on((tools.handler)(name.into(), args));
    assert_eq!(call(&tools, TOOL_SAVE, json!({"name":"x1","description":"d","when":"w","script":"true"})).unwrap_err(), "Unknown PandaCode tool.");
    assert_eq!(call(&tools, TOOL_RUN, json!({"name":"build-app"})).unwrap_err(), "Unknown PandaCode tool.");
    assert_eq!(call(&tools, TOOL_LIST, json!({})).unwrap()["tools"][0]["name"], "build-app");
    // The same access outside Plan: Full access runs the saved tool without an approval.
    let full = test_host(base.0.clone(), "p1", root.0.clone(), "s", "full");
    assert!(full.approval_tools.contains(TOOL_RUN));
    assert!(call(&full, TOOL_RUN, json!({"name":"build-app"})).is_ok());
}

#[test]
fn agents_save_list_and_run_through_the_host() {
    let (base, root) = (temp(), temp());
    let first = host(None, full_ctx(&base, &root, "s1"), Arc::new(AtomicBool::new(false)), false);
    let saved = tauri::async_runtime::block_on((first.handler)(TOOL_SAVE.into(), json!({"name":"greet","description":"Prints a greeting","when":"to greet","params":[{"name":"who","required":true}],"script":"echo \"hi $PC_WHO\""}))).unwrap();
    let tools = host(None, full_ctx(&base, &root, "s1"), Arc::new(AtomicBool::new(false)), false);
    let call = |name: &str, args: Value| tauri::async_runtime::block_on((tools.handler)(name.into(), args));
    assert_eq!(saved, json!({"saved":"greet","version":1,"scope":"project","run":"pandacode_tool_run {name, args}"}));
    assert!(call(TOOL_SAVE, json!({"name":"x1","description":"d","when":"w","script":"true","extra":1})).is_err());
    let ran = call(TOOL_RUN, json!({"name":"greet","args":{"who":"you"}})).unwrap();
    assert_eq!((ran["stdout"].as_str(), ran["version"].as_u64()), (Some("hi you\n"), Some(1)));
    let listed = call(TOOL_LIST, json!({})).unwrap();
    assert_eq!((listed["tools"][0]["uses"].as_u64(), listed["tools"][0]["scope"].as_str()), (Some(1), Some("project")));
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    store::set_disabled(&project, "greet", true).unwrap();
    assert!(call(TOOL_RUN, json!({"name":"greet","args":{"who":"x"}})).unwrap_err().contains("disabled"));
    // The per-message catalog lists the saved tool, and leaves it out while disabled.
    assert!(catalog_text(visible(&base.0, "p1")).is_empty(), "disabled tools are not advertised");
    store::set_disabled(&project, "greet", false).unwrap();
    assert!(catalog_text(visible(&base.0, "p1")).contains("- greet(who) — to greet"));
}

#[test]
fn an_empty_catalog_lists_the_same_tools_as_a_full_one() {
    let (base, root) = (temp(), temp());
    let names = |plan| host(None, ctx(&base, &root, "s"), Arc::default(), plan).tools.iter().map(|spec| spec["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let specs_now = || host(None, ctx(&base, &root, "s"), Arc::default(), false).tools;
    let empty = specs_now();
    assert_eq!(names(false), [TOOL_LIST, TOOL_SAVE, TOOL_RUN]);
    assert_eq!(names(true), [TOOL_LIST]);
    // A run with nothing saved fails like any unknown name.
    let tools = host(None, full_ctx(&base, &root, "s"), Arc::default(), false);
    let missing = tauri::async_runtime::block_on((tools.handler)(TOOL_RUN.into(), json!({"name": "x1"})));
    assert!(missing.unwrap_err().contains("No tool named x1"));
    // The first tool, disabled or global ones change no byte of the listing.
    test_save(&base.0, "p1", "build-app", "true");
    assert_eq!(specs_now(), empty);
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    store::set_disabled(&project, "build-app", true).unwrap();
    let global = store::scope_dir(&base.0, None).unwrap();
    save(&global, draft("ship-it", "true", Vec::new()), author("s"), 1).unwrap();
    assert_eq!(specs_now(), empty);
}

#[test]
fn the_offered_tools_stay_the_same_whatever_the_catalog_holds() {
    // The warm agent's key holds the tool catalog: no save, failed or not, changes it.
    let (base, root) = (temp(), temp());
    let offered = || host(None, ctx(&base, &root, "s"), Arc::default(), false).tools;
    let before = offered();
    let failed = json!({"name": "bad name", "description": "d", "when": "w", "script": "true"});
    assert!(tauri::async_runtime::block_on((host(None, ctx(&base, &root, "s"), Arc::default(), false).handler)(TOOL_SAVE.into(), failed)).is_err());
    test_save(&base.0, "other", "lint-all", "true");
    assert_eq!(offered(), before, "a failed save or another project's tool keeps it");
    test_save(&base.0, "p1", "build-app", "true");
    assert_eq!(offered(), before, "nor the first tool");
}

#[test]
fn settings_listing_reports_directory_errors_but_allows_absent_folders() {
    let base = temp();
    let fresh = ipc::listing(&base.0.join("absent"), str::to_owned).unwrap();
    assert!(fresh.global.is_empty() && fresh.projects.is_empty());
    for relative in ["global", "projects", "projects/p1"] {
        let path = base.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not a directory").unwrap();
        assert!(ipc::listing(&base.0, str::to_owned).is_err(), "{relative} must report a listing error");
        assert!(store::load_all(&path).is_empty(), "the agent catalog stays fail-soft");
        std::fs::remove_file(path).unwrap();
    }
}
