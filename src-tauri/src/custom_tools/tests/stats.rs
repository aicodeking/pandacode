use super::*;

#[test]
fn output_keeps_the_tail_of_each_stream_and_failures_carry_a_fix() {
    let dir = temp();
    let loud = tool("loud", "i=0; while [ $i -lt 3000 ]; do echo \"line $i\"; i=$((i+1)); done; echo last >&2; exit 3");
    let reply = run::execute(&dir.0, &loud, &Value::Null, &AtomicBool::new(false)).reply.unwrap();
    let stdout = reply["stdout"].as_str().unwrap();
    assert!(stdout.len() <= run::KEEP && stdout.ends_with("line 2999\n"));
    assert_eq!((reply["truncated"].as_bool(), reply["exit"].as_i64(), reply["stderr"].as_str()), (Some(true), Some(3), Some("last\n")));
    assert!(reply["fix"].as_str().unwrap().contains("same name"));
    assert_eq!(run::tail("aé".as_bytes(), 1), ("".into(), true));
}

#[test]
fn stats_count_runs_and_keep_the_last_fifty_tasks() {
    let dir = temp();
    for at in 0..55 {
        store::record(&dir.0, "t1", &format!("s{at}"), Some(if at % 5 == 0 { 1 } else { 0 }), at).unwrap();
    }
    store::record(&dir.0, "t1", "s10", Some(0), 99).unwrap();
    let stats = store::read_stats(&dir.0).remove("t1").unwrap();
    assert_eq!((stats.uses, stats.failures, stats.last_used_at, stats.last_exit), (56, 11, Some(99), Some(0)));
    assert_eq!(stats.tasks.len(), 50);
    assert_eq!(stats.tasks.last().unwrap(), "s10");
    assert!(!stats.tasks.contains(&"s0".to_owned()));
}

#[test]
fn in_flight_stats_follow_a_tool_to_either_scope() {
    let base = temp();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    let global = store::scope_dir(&base.0, None).unwrap();
    let name = "deploy-it";
    let original = save(&project, draft(name, "echo p", Vec::new()), author("s"), 1).unwrap();
    assert!(!original.id.is_empty());
    let updated = save(&project, draft(name, "echo updated", Vec::new()), author("s"), 2).unwrap();
    assert_eq!(updated.id, original.id);
    store::set_disabled(&project, name, true).unwrap();
    assert_eq!(store::load(&project, name).unwrap().id, original.id);

    store::move_tool(&project, &global, name).unwrap();
    assert_eq!(store::record_for_tool(&base.0, "p1", Scope::Project, &original, "s", Some(0), 3), Ok(true));
    assert_eq!(store::read_stats(&global)[name].uses, 1);
    assert!(!store::read_stats(&project).contains_key(name));

    store::move_tool(&global, &project, name).unwrap();
    assert_eq!(store::record_for_tool(&base.0, "p1", Scope::Global, &updated, "s", Some(0), 4), Ok(true));
    assert_eq!(store::read_stats(&project)[name].uses, 2);
    assert!(!store::read_stats(&global).contains_key(name));
}

#[test]
fn in_flight_global_tool_moved_to_another_project_keeps_its_stats() {
    let base = temp();
    let global = store::scope_dir(&base.0, None).unwrap();
    let p1 = store::scope_dir(&base.0, Some("p1")).unwrap();
    let p2 = store::scope_dir(&base.0, Some("p2")).unwrap();
    let name = "deploy-it";
    let original = save(&global, draft(name, "echo global", Vec::new()), author("s"), 1).unwrap();
    store::record(&global, name, "previous", Some(0), 2).unwrap();
    save(&p1, draft(name, "echo p1", Vec::new()), author("s"), 2).unwrap();
    store::move_tool(&global, &p2, name).unwrap();

    assert_eq!(store::record_for_tool(&base.0, "p1", Scope::Global, &original, "s", Some(1), 3), Ok(true));
    let stats = &store::read_stats(&p2)[name];
    assert_eq!((stats.uses, stats.failures, stats.last_used_at, stats.last_exit), (2, 1, Some(3), Some(1)));
    assert_eq!(stats.tasks, ["previous", "s"]);
    assert!(store::read_stats(&p1).is_empty());
    assert!(store::read_stats(&global).is_empty());
}

#[test]
fn in_flight_project_tool_moved_via_global_to_another_project_keeps_its_stats() {
    let base = temp();
    let global = store::scope_dir(&base.0, None).unwrap();
    let p1 = store::scope_dir(&base.0, Some("p1")).unwrap();
    let p2 = store::scope_dir(&base.0, Some("p2")).unwrap();
    let name = "deploy-it";
    let original = save(&p1, draft(name, "echo p1", Vec::new()), author("s"), 1).unwrap();
    store::record(&p1, name, "previous", Some(0), 2).unwrap();
    store::move_tool(&p1, &global, name).unwrap();
    store::move_tool(&global, &p2, name).unwrap();
    save(&p1, draft(name, "echo replacement", Vec::new()), author("s"), 3).unwrap();

    assert_eq!(store::record_for_tool(&base.0, "p1", Scope::Project, &original, "s", Some(1), 4), Ok(true));
    let stats = &store::read_stats(&p2)[name];
    assert_eq!((stats.uses, stats.failures, stats.last_used_at, stats.last_exit), (2, 1, Some(4), Some(1)));
    assert_eq!(stats.tasks, ["previous", "s"]);
    assert!(store::read_stats(&p1).is_empty());
    assert!(store::read_stats(&global).is_empty());
}

#[cfg(unix)]
#[test]
fn in_flight_stats_lookup_continues_past_an_unreadable_project() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let base = temp();
    let global = store::scope_dir(&base.0, None).unwrap();
    let projects = base.0.join("projects");
    std::fs::create_dir_all(projects.join("p1")).unwrap();
    std::fs::create_dir(projects.join("p2")).unwrap();
    // Make the first entry unreadable regardless of the filesystem's iteration order.
    let mut entries = std::fs::read_dir(projects).unwrap();
    let unreadable = entries.next().unwrap().unwrap().path();
    let target = entries.next().unwrap().unwrap().path();

    let name = "deploy-it";
    let original = save(&global, draft(name, "echo global", Vec::new()), author("s"), 1).unwrap();
    store::move_tool(&global, &target, name).unwrap();
    let _restore_mode = RestoreMode::set(unreadable, 0o000, 0o755);
    let record = || store::record_for_tool(&base.0, "source", Scope::Global, &original, "s", Some(0), 2);

    assert_eq!(record(), Ok(true));
    assert_eq!(store::read_stats(&target)[name].uses, 1);
    store::delete(&target, name).unwrap();
    let error = record().unwrap_err();
    assert!(error.starts_with("Could not read the tool folder: "), "{error}");
}

#[test]
fn in_flight_stats_skip_a_deleted_tool_and_its_same_name_replacement() {
    let base = temp();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    let name = "deploy-it";
    let original = save(&project, draft(name, "echo p", Vec::new()), author("s"), 1).unwrap();
    store::delete(&project, name).unwrap();
    let record = || store::record_for_tool(&base.0, "p1", Scope::Project, &original, "s", Some(0), 2);
    assert_eq!(record(), Ok(false));
    assert!(!store::read_stats(&project).contains_key(name));

    let replacement = save(&project, draft(name, "echo p", Vec::new()), author("s"), 1).unwrap();
    assert_ne!(replacement.id, original.id);
    assert_eq!(record(), Ok(false));
    assert_eq!(visible(&base.0, "p1")[0].1.uses, 0);
}

#[test]
fn moving_carries_stats_and_refuses_a_taken_name() {
    let base = temp();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    let global = store::scope_dir(&base.0, None).unwrap();
    save(&project, draft("deploy-it", "echo p", Vec::new()), author("s"), 1).unwrap();
    store::record(&project, "deploy-it", "s", Some(0), 5).unwrap();
    // A drop onto its own scope changes nothing (without the guard it would be "already exists").
    store::move_tool(&project, &project, "deploy-it").unwrap();
    assert_eq!((store::load(&project, "deploy-it").unwrap().script.as_str(), store::read_stats(&project)["deploy-it"].uses), ("echo p", 1));
    store::move_tool(&project, &global, "deploy-it").unwrap();
    assert!(store::load(&project, "deploy-it").is_none());
    assert_eq!(store::read_stats(&global)["deploy-it"].uses, 1);
    assert!(!store::read_stats(&project).contains_key("deploy-it"));
    save(&project, draft("deploy-it", "echo again", Vec::new()), author("s"), 1).unwrap();
    assert_eq!(store::move_tool(&project, &global, "deploy-it").unwrap_err(), "A tool named deploy-it already exists there.");
    let listed = ipc::listing(&base.0, |id| format!("name of {id}")).unwrap();
    assert_eq!((listed.global.len(), listed.projects[0].project_name.as_str()), (1, "name of p1"));
    assert_eq!(serde_json::to_value(&listed.global[0]).unwrap()["scope"], "global");
    store::delete(&project, "deploy-it").unwrap();
    assert!(ipc::listing(&base.0, |id| id.into()).unwrap().projects.is_empty(), "projects without tools are left out");
}
