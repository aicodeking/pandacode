use super::*;

#[cfg(unix)]
#[test]
fn failed_move_leaves_source_and_stats_intact_and_retry_succeeds() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let base = temp();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    let global = store::scope_dir(&base.0, None).unwrap();
    save(&project, draft("deploy-it", "echo p", Vec::new()), author("s"), 1).unwrap();
    save(&project, draft("no-stats", "echo plain", Vec::new()), author("s"), 1).unwrap();
    store::record(&project, "deploy-it", "s1", Some(1), 10).unwrap();
    store::record(&project, "deploy-it", "s2", Some(0), 42).unwrap();
    let expected_stats = store::read_stats(&project).remove("deploy-it").unwrap();

    // Read-only source dir: move must fail cleanly without leaving copies or stats in global.
    let lock_project = RestoreMode::set(project.clone(), 0o555, 0o755);
    assert!(store::move_tool(&project, &global, "deploy-it").is_err());
    assert!(store::move_tool(&project, &global, "no-stats").is_err());
    assert!(store::load(&global, "deploy-it").is_none());
    assert!(store::load(&global, "no-stats").is_none());
    assert!(!global.join("deploy-it.json").exists());
    assert!(!global.join("no-stats.json").exists());
    assert!(!store::read_stats(&global).contains_key("deploy-it"));
    assert_eq!(store::read_stats(&project)["deploy-it"], expected_stats);
    let listed = ipc::listing(&base.0, str::to_owned).unwrap();
    assert!(listed.global.is_empty(), "failed move must not leave anything in global");
    assert_eq!(listed.projects.len(), 1);
    let project_names: Vec<&str> = listed.projects[0].tools.iter().map(|t| t.tool.name.as_str()).collect();
    assert_eq!(project_names, ["deploy-it", "no-stats"]);
    assert_eq!(listed.projects[0].tools[0].stats, expected_stats);

    // Restoring permissions lets retry succeed with stats intact and nothing left in project.
    drop(lock_project);
    store::move_tool(&project, &global, "deploy-it").unwrap();
    store::move_tool(&project, &global, "no-stats").unwrap();
    let listed = ipc::listing(&base.0, str::to_owned).unwrap();
    assert!(listed.projects.is_empty());
    let global_names: Vec<&str> = listed.global.iter().map(|t| t.tool.name.as_str()).collect();
    assert_eq!(global_names, ["deploy-it", "no-stats"]);
    assert_eq!(listed.global[0].stats, expected_stats);
    assert!(!store::read_stats(&project).contains_key("deploy-it"));

    // Reverse direction (global -> project, where project dir already exists) also rolls back cleanly.
    let lock_global = RestoreMode::set(global.clone(), 0o555, 0o755);
    assert!(store::move_tool(&global, &project, "deploy-it").is_err());
    assert!(store::load(&project, "deploy-it").is_none());
    assert!(!store::read_stats(&project).contains_key("deploy-it"));
    assert_eq!(store::read_stats(&global)["deploy-it"], expected_stats);
    drop(lock_global);
    store::move_tool(&global, &project, "deploy-it").unwrap();
    let listed = ipc::listing(&base.0, str::to_owned).unwrap();
    assert_eq!(listed.global.iter().map(|t| t.tool.name.as_str()).collect::<Vec<_>>(), ["no-stats"]);
    assert_eq!(listed.projects.len(), 1);
    assert_eq!(listed.projects[0].tools[0].tool.name, "deploy-it");
    assert_eq!(listed.projects[0].tools[0].stats, expected_stats);
    assert!(!store::read_stats(&global).contains_key("deploy-it"));
}

#[cfg(unix)]
#[test]
fn settings_listing_reports_unsearchable_scope_and_unreadable_tool_files() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let base = temp();
    let global = store::scope_dir(&base.0, None).unwrap();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    save(&global, draft("global-tool", "echo g", Vec::new()), author("s"), 1).unwrap();
    save(&project, draft("proj-tool", "echo p", Vec::new()), author("s"), 1).unwrap();

    // Enumerable but unsearchable (0444) global dir containing a valid tool must error in Settings.
    let lock_global = RestoreMode::set(global.clone(), 0o444, 0o755);
    assert!(ipc::listing(&base.0, str::to_owned).is_err(), "0444 global dir must not silently list empty");
    assert!(store::try_load_all(&global).is_err());
    assert!(store::load_all(&global).is_empty(), "agent catalog stays fail-soft");
    drop(lock_global);

    // Enumerable but unsearchable (0444) project dir containing a valid tool must error in Settings.
    let lock_project = RestoreMode::set(project.clone(), 0o444, 0o755);
    assert!(ipc::listing(&base.0, str::to_owned).is_err(), "0444 project dir must not silently list empty");
    assert!(store::try_load_all(&project).is_err());
    assert!(store::load_all(&project).is_empty(), "agent catalog stays fail-soft");
    drop(lock_project);

    // Enumerable but unsearchable (0444) projects root must also error in Settings.
    let lock_projects = RestoreMode::set(base.0.join("projects"), 0o444, 0o755);
    assert!(ipc::listing(&base.0, str::to_owned).is_err(), "0444 projects root must report an access error");
    drop(lock_projects);

    // An unreadable tool file inside a normal directory must also error in Settings.
    let lock_file = RestoreMode::set(project.join("proj-tool.json"), 0o000, 0o644);
    assert!(ipc::listing(&base.0, str::to_owned).is_err(), "0000 tool file must report an access error");
    assert!(store::load_all(&project).is_empty(), "agent catalog stays fail-soft");
    drop(lock_file);

    // Symlinks, invalid JSON and non-UTF-8 files stay ignored instead of failing Settings.
    std::os::unix::fs::symlink(project.join("proj-tool.json"), project.join("link-tool.json")).unwrap();
    std::fs::write(project.join("broken-tool.json"), "{not json").unwrap();
    std::fs::write(project.join("binary-tool.json"), [0xff, 0xfe, 0x00]).unwrap();
    let listed = ipc::listing(&base.0, str::to_owned).unwrap();
    assert_eq!(listed.global.len(), 1);
    assert_eq!(listed.projects.len(), 1);
    assert_eq!(listed.projects[0].tools.len(), 1);
    assert_eq!(listed.projects[0].tools[0].tool.name, "proj-tool");
}

#[cfg(unix)]
#[test]
fn unreadable_stats_refuse_move_without_wiping_either_scope() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let base = temp();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    let global = store::scope_dir(&base.0, None).unwrap();
    save(&project, draft("deploy-it", "echo p", Vec::new()), author("s"), 1).unwrap();
    save(&project, draft("other-proj", "echo o", Vec::new()), author("s"), 1).unwrap();
    save(&global, draft("existing-global", "echo g", Vec::new()), author("s"), 1).unwrap();
    store::record(&project, "deploy-it", "s1", Some(0), 10).unwrap();
    store::record(&project, "other-proj", "s1", Some(1), 11).unwrap();
    store::record(&global, "existing-global", "s2", Some(0), 20).unwrap();
    let expected_project_stats = store::try_read_stats(&project).unwrap();
    let expected_global_stats = store::try_read_stats(&global).unwrap();

    // Unreadable source .stats.json: move must fail and leave both scopes untouched.
    let lock_from = RestoreMode::set(project.join(".stats.json"), 0o000, 0o644);
    assert!(store::move_tool(&project, &global, "deploy-it").is_err());
    assert!(store::load(&project, "deploy-it").is_some());
    assert!(!global.join("deploy-it.json").exists());
    assert_eq!(store::try_read_stats(&global).unwrap(), expected_global_stats);
    drop(lock_from);
    assert_eq!(store::try_read_stats(&project).unwrap(), expected_project_stats);

    // Unreadable destination .stats.json: move must fail and never wipe existing destination stats.
    let lock_to = RestoreMode::set(global.join(".stats.json"), 0o000, 0o644);
    assert!(store::move_tool(&project, &global, "deploy-it").is_err());
    assert!(store::load(&project, "deploy-it").is_some());
    assert!(!global.join("deploy-it.json").exists());
    assert_eq!(store::try_read_stats(&project).unwrap(), expected_project_stats);
    drop(lock_to);
    assert_eq!(store::try_read_stats(&global).unwrap(), expected_global_stats);

    // Restoring permissions lets retry succeed while preserving every tool's stats.
    store::move_tool(&project, &global, "deploy-it").unwrap();
    assert!(store::load(&project, "deploy-it").is_none());
    assert!(store::load(&global, "deploy-it").is_some());
    let project_after = store::try_read_stats(&project).unwrap();
    let global_after = store::try_read_stats(&global).unwrap();
    assert!(!project_after.contains_key("deploy-it"));
    assert_eq!(project_after["other-proj"], expected_project_stats["other-proj"]);
    assert_eq!(global_after["deploy-it"], expected_project_stats["deploy-it"]);
    assert_eq!(global_after["existing-global"], expected_global_stats["existing-global"]);
}

#[cfg(unix)]
#[test]
fn unreadable_stats_refuse_record_and_delete_without_wiping_stats() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = temp();
    save(&dir.0, draft("tool-a", "echo a", Vec::new()), author("s"), 1).unwrap();
    save(&dir.0, draft("tool-b", "echo b", Vec::new()), author("s"), 1).unwrap();
    store::record(&dir.0, "tool-a", "s1", Some(0), 10).unwrap();
    store::record(&dir.0, "tool-b", "s2", Some(1), 12).unwrap();
    let expected = store::try_read_stats(&dir.0).unwrap();

    let lock_stats = RestoreMode::set(dir.0.join(".stats.json"), 0o000, 0o644);
    assert!(store::record(&dir.0, "tool-a", "s3", Some(0), 20).is_err());
    assert!(store::record(&dir.0, "new-tool", "s3", Some(0), 21).is_err());
    assert!(store::delete(&dir.0, "tool-a").is_err());
    assert!(store::load(&dir.0, "tool-a").is_some(), "failed delete must not remove the tool file");
    drop(lock_stats);

    assert_eq!(store::try_read_stats(&dir.0).unwrap(), expected, "unreadable .stats.json must not be wiped");

    store::record(&dir.0, "tool-a", "s3", Some(0), 20).unwrap();
    assert_eq!(store::try_read_stats(&dir.0).unwrap()["tool-a"].uses, 2);
    store::delete(&dir.0, "tool-a").unwrap();
    assert!(store::load(&dir.0, "tool-a").is_none());
    let after = store::try_read_stats(&dir.0).unwrap();
    assert!(!after.contains_key("tool-a"));
    assert_eq!(after["tool-b"], expected["tool-b"]);
}

#[cfg(unix)]
#[test]
fn set_disabled_reports_unreadable_tool_file_instead_of_missing() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = temp();
    save(&dir.0, draft("toggle-me", "echo hi", Vec::new()), author("s"), 1).unwrap();
    assert_eq!(store::set_disabled(&dir.0, "missing-tool", true).unwrap_err(), "No such tool.");

    let lock_file = RestoreMode::set(dir.0.join("toggle-me.json"), 0o000, 0o644);
    let err = store::set_disabled(&dir.0, "toggle-me", true).unwrap_err();
    assert_ne!(err, "No such tool.");
    assert!(err.contains("Could not read the tool folder"), "{err}");
    drop(lock_file);

    assert!(!store::load(&dir.0, "toggle-me").unwrap().disabled);
    store::set_disabled(&dir.0, "toggle-me", true).unwrap();
    assert!(store::load(&dir.0, "toggle-me").unwrap().disabled);
}

#[cfg(unix)]
#[test]
fn settings_listing_reports_unreadable_stats_files() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let base = temp();
    let global = store::scope_dir(&base.0, None).unwrap();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    save(&global, draft("global-tool", "echo g", Vec::new()), author("s"), 1).unwrap();
    save(&project, draft("proj-tool", "echo p", Vec::new()), author("s"), 1).unwrap();
    store::record(&global, "global-tool", "s1", Some(0), 10).unwrap();
    store::record(&project, "proj-tool", "s2", Some(0), 20).unwrap();

    let lock_global = RestoreMode::set(global.join(".stats.json"), 0o000, 0o644);
    assert!(ipc::listing(&base.0, str::to_owned).is_err(), "0000 global .stats.json must report an error in Settings");
    assert!(store::try_read_stats(&global).is_err());
    assert_eq!(visible(&base.0, "p1").len(), 2, "agent catalog stays fail-soft");
    drop(lock_global);

    let lock_project = RestoreMode::set(project.join(".stats.json"), 0o000, 0o644);
    assert!(ipc::listing(&base.0, str::to_owned).is_err(), "0000 project .stats.json must report an error in Settings");
    assert!(store::try_read_stats(&project).is_err());
    assert_eq!(visible(&base.0, "p1").len(), 2, "agent catalog stays fail-soft");
    drop(lock_project);

    let listed = ipc::listing(&base.0, str::to_owned).unwrap();
    assert_eq!(listed.global[0].stats.uses, 1);
    assert_eq!(listed.projects[0].tools[0].stats.uses, 1);

    // Invalid JSON in .stats.json stays non-fatal in Settings (consistent with broken tool files).
    std::fs::write(project.join(".stats.json"), "{not json").unwrap();
    let listed = ipc::listing(&base.0, str::to_owned).unwrap();
    assert_eq!(listed.projects[0].tools[0].stats.uses, 0);
}

#[cfg(unix)]
#[test]
fn save_refuses_to_overwrite_unreadable_tool_file() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = temp();
    save(&dir.0, draft("protected", "echo v1", Vec::new()), author("a"), 10).unwrap();
    store::set_disabled(&dir.0, "protected", true).unwrap();

    let lock_file = RestoreMode::set(dir.0.join("protected.json"), 0o000, 0o644);
    let err = save(&dir.0, draft("protected", "echo v2", Vec::new()), author("b"), 20).unwrap_err();
    assert!(err.contains("Could not read the tool folder"), "{err}");
    drop(lock_file);

    let kept = store::try_load(&dir.0, "protected").unwrap().unwrap();
    assert_eq!(
        (kept.version, kept.created_at, kept.created_by.session_id.as_str(), kept.script.as_str(), kept.disabled),
        (1, 10, "a", "echo v1", true)
    );

    let updated = save(&dir.0, draft("protected", "echo v2", Vec::new()), author("b"), 20).unwrap();
    assert_eq!((updated.version, updated.created_at, updated.disabled), (2, 10, true));
}

#[cfg(unix)]
#[test]
fn resolve_and_run_fail_closed_on_unreadable_project_tool() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (base, root) = (temp(), temp());
    let global = store::scope_dir(&base.0, None).unwrap();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    save(&global, draft("shadowed", "echo global", Vec::new()), author("s"), 1).unwrap();
    save(&global, draft("only-global", "echo g", Vec::new()), author("s"), 1).unwrap();
    save(&project, draft("shadowed", "echo project", Vec::new()), author("s"), 1).unwrap();

    let session = format!("resolve-eacces-{}", uuid::Uuid::new_v4());
    approval::register(&session, approval::Place { base: base.0.clone(), project: "p1".into() });

    let lock_file = RestoreMode::set(project.join("shadowed.json"), 0o000, 0o644);
    let resolve_err = resolve(&base.0, "p1", "shadowed").unwrap_err();
    assert!(resolve_err.contains("Could not read the tool folder"), "{resolve_err}");
    let tools = host(None, full_ctx(&base, &root, &session), Arc::default(), false);
    let run_err = tauri::async_runtime::block_on((tools.handler)(TOOL_RUN.into(), json!({"name": "shadowed"}))).unwrap_err();
    assert!(run_err.contains("Could not read the tool folder"), "{run_err}");
    let prep_err = approval::prepare(&session, "req-eacces", TOOL_RUN, &json!({"name": "shadowed"})).unwrap().unwrap_err();
    assert!(prep_err.contains("Could not read the tool folder"), "{prep_err}");
    assert_eq!(resolve(&base.0, "p1", "only-global").unwrap().unwrap().1, Scope::Global);
    drop(lock_file);

    let (found, scope) = resolve(&base.0, "p1", "shadowed").unwrap().unwrap();
    assert_eq!((found.script.as_str(), scope), ("echo project", Scope::Project));
    let ran = tauri::async_runtime::block_on((tools.handler)(TOOL_RUN.into(), json!({"name": "shadowed"}))).unwrap();
    assert_eq!(ran["stdout"], "project\n");
    run_ended(&session);
}
