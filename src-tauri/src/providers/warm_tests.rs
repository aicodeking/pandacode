use super::*;
#[cfg(unix)]
use super::budget_tests::born_after;

#[test]
fn skill_manager_disabled_skills_invalidate_a_warm_launch() {
    let config = crate::providers::tests::config("claude");
    let none = std::collections::BTreeSet::new();
    let disabled = std::collections::BTreeSet::from(["alpha".into()]);
    assert_ne!(
        key_with_disabled(&config, &[], "", &none, &[], None),
        key_with_disabled(&config, &[], "", &disabled, &[], None)
    );
}

#[test]
fn skill_manager_warm_spare_applies_the_same_skill_instructions_as_a_cold_launch() {
    let disabled = std::collections::BTreeSet::from(["Friendly skill".into()]);
    let base = crate::providers::tests::config("claude");
    // Cold path: run_inner applies the reminder, then keys the launch.
    let mut cold = base.clone();
    crate::skill_manager::apply_instructions(&mut cold, &disabled);
    let spare = prepared(base.clone(), &disabled);
    assert!(spare.instructions.contains("Friendly skill"));
    assert_eq!(
        key_with_disabled(&spare, &[], "", &disabled, &[], None),
        key_with_disabled(&cold, &[], "", &disabled, &[], None)
    );
    // Applying twice (spare prepared, then adopted by run_inner) changes nothing.
    assert_eq!(
        prepared(spare.clone(), &disabled).instructions,
        spare.instructions
    );
    let mut command = Command::new("claude");
    configure_command_with_skills(&mut command, &spare, &disabled);
    let args: Vec<_> = command
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args
        .windows(2)
        .any(|a| a[0] == "--append-system-prompt" && a[1].contains("Friendly skill")));
}

#[test]
fn a_warm_agent_is_used_only_for_the_exact_launch_it_was_started_for() {
    let base = crate::providers::tests::config("claude");
    let tools = vec![json!({"type":"function","name":"pandacode_title"})];
    let original = key(&base, &tools);
    assert_eq!(original, key(&base.clone(), &tools));
    let changed = |edit: fn(&mut RunConfig)| { let mut config = base.clone(); edit(&mut config); key(&config, &tools) };
    for different in [
        changed(|c| c.model = "claude-sonnet-5-5".into()),
        changed(|c| c.mode = "full".into()),
        changed(|c| c.reasoning_effort = Some("high".into())),
        changed(|c| c.resume_id = Some("another".into())),
        changed(|c| c.instructions = "new".into()),
        key(&base, &[]),
        key_with(&base, &tools, "work#1"),
    ] {
        assert_ne!(different, original);
    }
    // A spare started before the telemetry switch changed is never adopted.
    super::super::privacy::FORCE.with(|force| force.set(Some(true)));
    assert_ne!(key(&base, &tools), original);
    super::super::privacy::FORCE.with(|force| force.set(None));
    // A different named connection, or a saved change to the same one, starts cold.
    for different in [key_with(&base, &tools, "personal#1"), key_with(&base, &tools, "work#2")] {
        assert_ne!(different, key_with(&base, &tools, "work#1"));
    }
    // Relays, goals and skills always start cold.
    assert!(supported(&base));
    assert!(!supported(&crate::providers::tests::config("glm")));
    assert!(!supported(&RunConfig { skill: Some(("review".into(), PathBuf::from("/skills/review"))), ..base.clone() }));
}

#[test]
fn toggling_colab_mcp_starts_the_next_turn_cold() {
    let config = crate::providers::tests::config("claude");
    let none = std::collections::BTreeSet::new();
    let colab = |args: &str| vec![mcp_host::Stdio::new(mcp_host::COLAB_MCP, "/bin/uvx".into(), vec![args.into()])];
    let off = key_with_disabled(&config, &[], "", &none, &[], None);
    let on = key_with_disabled(&config, &[], "", &none, &colab("colab-mcp"), None);
    assert_ne!(off, on);
    assert_eq!(on, key_with_disabled(&config, &[], "", &none, &colab("colab-mcp"), None));
    assert_ne!(on, key_with_disabled(&config, &[], "", &none, &colab("other"), None));
    assert_eq!(miss(true, &off, &on, Duration::from_secs(1)).as_deref(), Some("changed: stdioMcp"));
}

#[test]
fn touching_the_same_claude_binary_changes_the_warm_launch_key() {
    let path = std::env::temp_dir().join(format!("pandacode-warm-binary-{}", uuid::Uuid::new_v4()));
    let file = std::fs::File::create(&path).unwrap();
    let config = crate::providers::tests::config("claude");
    let key = || key_with_disabled(&config, &[], "", &Default::default(), &[], Some(stamped_executable(&path)));
    let original = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    file.set_modified(original).unwrap();
    let before = key();
    assert_eq!(before, key());
    file.set_modified(original + Duration::from_secs(2)).unwrap();
    let after = key();
    drop(file);
    std::fs::remove_file(path).unwrap();
    assert_eq!(miss(true, &before, &after, Duration::from_secs(1)).as_deref(), Some("changed: executable"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_warm_spare_from_a_launcher_shim_is_discarded_after_its_target_changes() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let mut config = super::super::tests::config("claude");
    config.session_id = crate::storage::id();
    let dir = std::env::temp_dir().join(format!("pandacode-warm-shim-{}", config.session_id));
    config.cwd = dir.clone();
    let shims = dir.join(".asdf/shims");
    std::fs::create_dir_all(&shims).unwrap();
    let shim = shims.join("claude");
    for (path, script) in [
        (&shim, "#!/bin/sh\nexec \"$1\"\n"),
        (&dir.join("old"), "#!/bin/sh\nexec sleep 30\n"),
        (&dir.join("new"), "#!/bin/sh\nexit 0\n"),
    ] {
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let selected = dir.join("selected");
    symlink("old", &selected).unwrap();
    // Fix the child's selected target at spawn, even if it first runs after the switch.
    let old_target = selected.canonicalize().unwrap();
    let child = Command::new(&shim)
        .arg(&old_target)
        .current_dir(&dir)
        .kill_on_drop(true)
        .spawn().unwrap();

    let identity = stamped_executable(&shim);
    let disabled = Default::default();
    let connection = crate::connections::warm_key(&config.session_id, &config.provider);
    let spare = Spare {
        key: key_with_disabled(&config, &[], &connection, &disabled, &[], Some(identity.clone())),
        child,
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born: std::time::Instant::now(), touched: std::time::Instant::now(),
    };
    assert!(register(&config.session_id, &epoch(&config.session_id), spare) > 0);
    std::fs::remove_file(&selected).unwrap();
    symlink("new", &selected).unwrap();
    assert_ne!(old_target, selected.canonicalize().unwrap());
    assert_eq!(identity, stamped_executable(&shim));
    let adopted = take(&config.session_id, || launch_key(&config, &[], &disabled, &[], Some(&shim)));
    std::fs::remove_dir_all(dir).unwrap();
    assert!(adopted.is_none());
    assert!(!waiting(&config.session_id));
}

#[cfg(unix)]
#[test]
fn a_node_modules_cli_js_has_a_warm_launch_key_while_a_custom_wrapper_does_not() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let dir = std::env::temp_dir().join(format!("pandacode-warm-pkg-{}", uuid::Uuid::new_v4()));
    let pkg = dir.join("lib/node_modules/@anthropic-ai/claude-code");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::create_dir_all(&bin).unwrap();

    let cli_js = pkg.join("cli.js");
    std::fs::write(&cli_js, "#!/usr/bin/env node\nconsole.log('claude 1');\n").unwrap();
    std::fs::set_permissions(&cli_js, std::fs::Permissions::from_mode(0o755)).unwrap();
    let claude = bin.join("claude");
    symlink(&cli_js, &claude).unwrap();

    let wrapper = dir.join("custom-claude");
    std::fs::write(&wrapper, "#!/bin/sh\nexec claude \"$@\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let config = crate::providers::tests::config("claude");
    let disabled = Default::default();

    let (_, pkg_stamp) = stamped_executable(&claude);
    assert!(!pkg_stamp.unwrap().shim());
    let first_key = launch_key(&config, &[], &disabled, &[], Some(&claude))
        .expect("a package entrypoint script must produce a warm launch key");
    assert_eq!(Some(first_key.as_str()), launch_key(&config, &[], &disabled, &[], Some(&claude)).as_deref());

    std::fs::write(&cli_js, "#!/usr/bin/env node\nconsole.log('claude 2 upgraded');\n").unwrap();
    let upgraded_key = launch_key(&config, &[], &disabled, &[], Some(&claude))
        .expect("the upgraded package entrypoint still produces a warm launch key");
    assert_ne!(first_key, upgraded_key, "upgrading cli.js invalidates the previous warm launch key");

    let (_, wrapper_stamp) = stamped_executable(&wrapper);
    assert!(wrapper_stamp.unwrap().shim());
    assert!(
        launch_key(&config, &[], &disabled, &[], Some(&wrapper)).is_none(),
        "a dynamic wrapper script outside a package must disable warm spares"
    );

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_spare_started_before_isolate_agents_is_not_adopted() {
    let base = crate::providers::tests::config("claude");
    let disabled = Default::default();
    let before = key_with_disabled(&base, &[], "", &disabled, &[], None);
    crate::disclaim::set_isolated(true);
    let after = key_with_disabled(&base, &[], "", &disabled, &[], None);
    crate::disclaim::set_isolated(false);
    // `disclaim::active` is macOS-only; elsewhere isolation never applies.
    assert_eq!(before != after, cfg!(target_os = "macos"));
    if cfg!(target_os = "macos") {
        assert_eq!(miss(true, &before, &after, Duration::from_secs(1)).as_deref(), Some("changed: isolated"));
    }
}

#[test]
fn a_missed_warm_agent_names_what_changed() {
    let base = crate::providers::tests::config("claude");
    let original = key(&base, &[]);
    let fresh = Duration::from_secs(1);
    assert_eq!(miss(true, &original, &original, fresh), None);
    assert_eq!(miss(false, &original, &original, fresh).as_deref(), Some("its process exited"));
    assert_eq!(miss(true, &original, &original, Duration::ZERO).as_deref(), Some("it expired"));
    let next = key(&RunConfig { resume_id: Some("another".into()), model: "claude-sonnet-5-5".into(), ..base.clone() }, &[]);
    assert_eq!(miss(true, &original, &next, fresh).as_deref(), Some("changed: model, resume"));
}

#[cfg(unix)]
#[tokio::test]
async fn only_one_spare_is_kept_and_a_replaced_one_is_killed_and_reaped() {
    let spawn = |key: &str| {
        let mut command = Command::new("sleep");
        command.arg("30").kill_on_drop(true);
        let child = command.spawn().unwrap();
        Spare { key: key.into(), child, group: ProcessGroup::register(None), server: None, connection: None, born: std::time::Instant::now(), touched: std::time::Instant::now() }
    };
    let mut spares = HashMap::new();
    assert!(keep(&mut spares, "a".into(), spawn("one")).is_empty());
    let gone = keep(&mut spares, "b".into(), spawn("two"));
    assert_eq!(gone.len(), 1, "LIMIT is one");
    assert_eq!(gone[0].key, "one");
    assert!(spares.contains_key("b") && spares.len() == 1);
    let again = keep(&mut spares, "b".into(), spawn("three"));
    assert_eq!(again[0].key, "two", "the task's previous spare is replaced");
    let pids: Vec<u32> = gone.iter().chain(&again).chain(spares.values()).filter_map(|spare| spare.child.id()).collect();
    for spare in gone.into_iter().chain(again).chain(spares.into_values()) {
        retire(spare);
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while pids.iter().any(|pid| unsafe { libc::kill(*pid as i32, 0) } == 0) {
        assert!(std::time::Instant::now() < deadline, "retired spares are killed and reaped");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn a_warm_agent_waits_only_a_few_seconds() {
    assert_eq!(IDLE, Duration::from_secs(15));
    assert_eq!(LIMIT, 1);
    let base = crate::providers::tests::config("claude");
    let fast = RunConfig { codex_settings: Some(json!({"serviceTier":"fast"})), ..base.clone() };
    assert_ne!(key(&base, &[]), key(&fast, &[]), "fast mode is on the command line");
}

#[test]
fn a_typed_command_never_adopts_a_primed_spare() {
    assert!(adoptable("Explain this project"));
    assert!(adoptable("what does /etc/hosts hold?"));
    assert!(!adoptable("/compact"));
    assert!(!adoptable("  /review src"));
}

#[test]
fn any_leading_slash_prompt_rejects_warm_spare_adoption() {
    let long_slash = format!("/{}", "a".repeat(180));
    assert!(!adoptable("/c++"));
    assert!(!adoptable("/foo@bar"));
    assert!(!adoptable("  /c++"));
    assert!(!adoptable(&long_slash));
    assert!(adoptable("Explain how /c++ works"));
}

#[cfg(unix)]
#[tokio::test]
async fn an_expired_spare_is_retired_so_the_same_task_can_rearm() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    let launch = "warm-launch";
    let spare = |born| Spare {
        key: launch.into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born,
        touched: born,
    };
    pool().budget = SpawnBudget::default();
    let now = std::time::Instant::now();
    let recent_born = now - Duration::from_secs(5);
    assert!(register(&session_id, &epoch(&session_id), spare(recent_born)) > 0);
    let request = epoch(&session_id);
    pool().spares.get_mut(&session_id).unwrap().touched = now - IDLE;
    let reserved = reuse_or_reserve(&session_id, launch, request.ticket);
    assert!(matches!(reserved, Reuse::Spawn(_)));
    assert!(!waiting(&session_id), "the stale spare is removed even before its reaper runs");
    let fresh = register(&session_id, &request, spare(std::time::Instant::now()));
    assert!(fresh > 10_000 && fresh <= IDLE.as_millis() as u64);
    assert!(waiting(&session_id));
    if let Reuse::Spawn(reservation) = reserved {
        reservation.spawned();
    }
    discard(&session_id);
    pool().budget = SpawnBudget::default();
}

#[cfg(unix)]
#[tokio::test]
async fn a_touch_only_request_extends_a_matching_spare_but_never_spawns() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    let launch = "warm-launch";
    pool().budget = SpawnBudget::default();
    assert!(!has_spare(&session_id));
    let request = epoch(&session_id).touch_only();
    assert_eq!(reuse_or_reserve(&session_id, launch, request.ticket), Reuse::Nothing, "no spare: nothing spawns");
    assert!(pool().budget.spawns.is_empty(), "a refused touch takes no spawn slot");
    let born = std::time::Instant::now() - Duration::from_secs(12);
    let spare = Spare {
        key: launch.into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born,
        touched: born,
    };
    assert!(register(&session_id, &epoch(&session_id), spare) > 0);
    assert!(has_spare(&session_id));
    let request = epoch(&session_id).touch_only();
    let Reuse::Touched(after) = reuse_or_reserve(&session_id, launch, request.ticket) else { panic!("expected a touch") };
    assert!(after > IDLE.as_millis() as u64 - 1_000);
    let request = epoch(&session_id).touch_only();
    assert_eq!(reuse_or_reserve(&session_id, "another-launch", request.ticket), Reuse::Nothing, "a different launch is not replaced");
    assert_eq!(pool().spares[&session_id].born, born, "the live spare is kept");
    assert!(pool().budget.spawns.is_empty());
    let full = epoch(&session_id);
    assert!(matches!(reuse_or_reserve(&session_id, "another-launch", full.ticket), Reuse::Spawn(_)), "an ordinary request still spawns");
    discard(&session_id);
    pool().budget = SpawnBudget::default();
}

#[cfg(unix)]
#[tokio::test]
async fn a_repeated_prewarm_for_the_same_launch_touches_the_spare() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    let launch = "warm-launch";
    let born = std::time::Instant::now() - Duration::from_secs(12);
    let spare = Spare {
        key: launch.into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born,
        touched: born,
    };
    let before = register(&session_id, &epoch(&session_id), spare);
    assert!(before > 0 && before <= 3_000, "{before} ms left before the touch");
    let budget_before = pool().budget.spawns.len();
    // Same key: the expiry moves to IDLE from now, nothing is spawned and no slot is taken.
    let request = epoch(&session_id);
    let Reuse::Touched(after) = reuse_or_reserve(&session_id, launch, request.ticket) else { panic!("expected a touch") };
    assert!(after > IDLE.as_millis() as u64 - 1_000, "{after} ms after the touch");
    assert_eq!(pool().spares[&session_id].born, born, "a touch keeps the same process");
    assert!(pool().spares[&session_id].touched > born);
    assert_eq!(pool().budget.spawns.len(), budget_before);
    // A different key does not touch: the spare's expiry is left alone.
    let touched = pool().spares[&session_id].touched;
    pool().budget = SpawnBudget::holding((0..SPAWN_CAP).map(|_| std::time::Instant::now()));
    let other = epoch(&session_id);
    assert_eq!(reuse_or_reserve(&session_id, "another-launch", other.ticket), Reuse::Nothing, "the cap refuses its spawn");
    assert_eq!(pool().spares[&session_id].touched, touched, "a different launch never extends the spare");
    // A superseded request touches nothing either.
    let stale = request.ticket;
    let _newer = epoch(&session_id);
    assert_eq!(reuse_or_reserve(&session_id, launch, stale), Reuse::Nothing);
    assert_eq!(pool().spares[&session_id].touched, touched);
    discard(&session_id);
    pool().budget = SpawnBudget::default();
}

#[cfg(unix)]
#[tokio::test]
async fn the_reaper_waits_out_each_touch() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    // Born long ago, touched just now: register's check reads the touch, so no CI stall between
    // the spawn and register can expire it, and a reaper keyed on `born` would retire it at once.
    let born = std::time::Instant::now() - IDLE - Duration::from_secs(10);
    let spare = Spare {
        key: "warm-launch".into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born,
        touched: std::time::Instant::now(),
    };
    assert!(register(&session_id, &epoch(&session_id), spare) > 0);
    pool().spares.get_mut(&session_id).unwrap().touched = std::time::Instant::now() - IDLE + Duration::from_millis(1_500);
    let reaper = tokio::spawn(reap_when_expired(session_id.clone(), born));
    // The current-thread runtime runs the reaper's first check before this task resumes.
    tokio::task::yield_now().await;
    assert!(!reaper.is_finished(), "the reaper is asleep until the touched expiry");
    assert!(waiting(&session_id), "the touched spare outlives its first expiry");
    tokio::time::timeout(Duration::from_secs(10), reaper).await.unwrap().unwrap();
    assert!(!waiting(&session_id), "and is retired at the touched one");
}

#[cfg(unix)]
#[tokio::test]
async fn adopting_a_spare_refunds_its_spawn_slot() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    let reserved = std::time::Instant::now();
    let born = born_after(reserved);
    pool().budget = SpawnBudget::holding([reserved - Duration::from_secs(1), reserved]);
    let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let spare = Spare { key: "launch-a".into(), child, group: ProcessGroup::register(None), server: None, connection: None, born, touched: std::time::Instant::now() };
    pool().spares.insert(session_id.clone(), spare);
    let mut adopted = take(&session_id, || Some("launch-a".into())).expect("the matching spare is adopted");
    assert_eq!(pool().budget.spawns, [reserved - Duration::from_secs(1)], "only the adopted spare's slot is refunded");
    // A spare retired without adoption keeps its slot.
    let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let spare = Spare { key: "launch-a".into(), child, group: ProcessGroup::register(None), server: None, connection: None, born, touched: std::time::Instant::now() };
    pool().spares.insert(session_id.clone(), spare);
    assert!(take(&session_id, || Some("launch-b".into())).is_none());
    assert_eq!(pool().budget.spawns.len(), 1, "a missed spare is wasted and keeps its slot");
    adopted.child.kill().await.unwrap();
    pool().budget = SpawnBudget::default();
}

#[cfg(unix)]
#[tokio::test]
async fn reordered_warm_ipc_preserves_the_newer_spare() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let older = crate::storage::id();
    let newer = crate::storage::id();
    let request = claim(&newer, 2).unwrap();
    let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let pid = child.id();
    let spare = Spare {
        key: "newer-launch".into(),
        child,
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born: std::time::Instant::now(), touched: std::time::Instant::now(),
    };
    assert!(register(&newer, &request, spare) > 0);
    assert!(claim(&older, 1).is_none(), "a stale prewarm gets no ticket and returns zero");
    assert!(claim(&older, 2).is_none(), "a duplicate prewarm is stale too");
    assert_eq!(pool().spares[&newer].child.id(), pid);

    let next = claim(&newer, 3).unwrap();
    assert!(matches!(reuse_or_reserve(&newer, "newer-launch", next.ticket), Reuse::Touched(ms) if ms > 0));
    cancel(None, Some(2));
    cancel(Some(&older), Some(2));
    assert_eq!(pool().spares[&newer].child.id(), pid);
    assert!(pool().is_current(next.ticket));

    cancel(Some(&older), Some(4));
    assert!(claim(&older, 4).is_none(), "even a cancellation of an untracked task advances the sequence");
    assert!(pool().is_current(next.ticket), "a scoped cancellation leaves the other request active");
    assert_eq!(pool().spares[&newer].child.id(), pid);
    cancel(Some(&newer), Some(4));
    assert!(!waiting(&newer), "a matching cancellation at the same sequence is accepted");
    assert!(!pool().is_current(next.ticket));

    let pending = epoch(&newer);
    discard_for_session(&newer);
    assert!(!pool().is_current(pending.ticket));
    assert_eq!(pool().last_caller_seq, Some(4));
    assert!(claim(&newer, 4).is_none(), "discard does not admit a duplicate sequence");
}

#[cfg(unix)]
#[tokio::test]
async fn early_stop_retires_the_warm_spare_and_invalidates_a_pending_prewarm() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let pid = child.id().unwrap() as i32;
    let spare = Spare {
        key: "early-stop".into(),
        child,
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born: std::time::Instant::now(), touched: std::time::Instant::now(),
    };
    assert!(register(&session_id, &epoch(&session_id), spare) > 0);
    let pending = epoch(&session_id);
    let stopped = AtomicBool::new(false);
    assert!(!crate::stopped_before_provider(&session_id, &stopped));
    assert!(waiting(&session_id));
    assert!(pool().is_current(pending.ticket));

    stopped.store(true, Ordering::SeqCst);
    assert!(crate::stopped_before_provider(&session_id, &stopped));
    let still_waiting = waiting(&session_id);
    let still_pending = pool().is_current(pending.ticket);
    discard(&session_id);
    assert!(!still_waiting, "Stop must remove the cached spare immediately");
    assert!(!still_pending, "an in-flight prewarm must no longer be eligible to register");
    tokio::time::timeout(Duration::from_secs(5), async {
        while unsafe { libc::kill(pid, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("the spare must be killed and reaped before its TTL");
}

#[cfg(unix)]
#[tokio::test]
async fn discard_for_session_only_clears_the_matching_spare_and_pending_launch() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let session_id = crate::storage::id();
    let other = crate::storage::id();
    let spare = Spare {
        key: "discarded-launch".into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born: std::time::Instant::now(), touched: std::time::Instant::now(),
    };
    assert!(register(&session_id, &epoch(&session_id), spare) > 0);
    let pending = epoch(&session_id);
    let last_caller_seq = pool().last_caller_seq;

    discard_for_session(&other);
    assert!(waiting(&session_id));
    assert!(pool().is_current(pending.ticket));

    discard_for_session(&session_id);
    assert!(!waiting(&session_id));
    let pool = pool();
    assert!(pool.active.is_none());
    assert_eq!(pool.last_caller_seq, last_caller_seq);
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_an_in_flight_prewarm_prevents_registration() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    for cancel in [discard as fn(&str), |_| discard_all(), |id| assert!(begin_run(id).is_none())] {
        let session_id = crate::storage::id();
        let request = epoch(&session_id);
        let child = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
        let spare = Spare {
            key: "cancelled-launch".into(),
            child,
            group: ProcessGroup::register(None),
            server: None,
            connection: None,
            born: std::time::Instant::now(), touched: std::time::Instant::now(),
        };
        cancel(&session_id);
        assert!(!pool().is_current(request.ticket), "cancellation invalidates pending work");
        let next_request = epoch(&session_id);
        assert_eq!(register(&session_id, &request, spare), 0);
        drop(request);
        assert!(pool().is_current(next_request.ticket), "a stale request cannot clear its replacement");
        assert!(!waiting(&session_id));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_late_prewarm_cannot_evict_the_newer_requests_spare() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let first = crate::storage::id();
    let second = crate::storage::id();
    let first_launch = epoch(&first);
    let second_launch = epoch(&second);
    let spare = |key: &str| Spare {
        key: key.into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born: std::time::Instant::now(), touched: std::time::Instant::now(),
    };
    assert!(register(&second, &second_launch, spare("newer request")) > 0);
    let late_registered = register(&first, &first_launch, spare("older request"));
    let newer_waiting = waiting(&second);
    let older_waiting = waiting(&first);
    discard(&first);
    discard(&second);
    assert_eq!(late_registered, 0, "the superseded request must be rejected");
    assert!(newer_waiting, "the newer request's spare must remain cached");
    assert!(!older_waiting, "the older request's spare must be discarded");
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_untracked_tasks_does_not_accumulate_warm_epochs() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let request = epoch(&crate::storage::id());
    for _ in 0..2048 {
        discard(&crate::storage::id());
    }
    {
        let pool = pool();
        assert_eq!(pool.last_ticket, request.ticket, "untracked tasks need no tickets");
        assert!(pool.is_current(request.ticket), "unrelated cancellations leave the active request alone");
    }
    drop(request);
    assert!(pool().active.is_none(), "an abandoned prewarm leaves no task state");
}

/// A fake Claude whose `initialize` reply takes a second, as a busy CLI's can: it logs each
/// stdin line, so the test sees what the run sent and in what order.
#[cfg(unix)]
const SLOW_INIT: &str = r#"
IFS= read -r init; printf '%s\n' "$init" >> "$1"
sleep 1
printf '%s\n' '{"type":"control_response","response":{"request_id":"pandacode-init","subtype":"success","response":{}}}'
printf 'replied\n' >> "$1"
IFS= read -r prompt; printf '%s\n' "$prompt" >> "$1"
printf '%s\n' '{"type":"system","subtype":"init","session_id":"warm-primed"}'
printf '%s\n' '{"type":"result","subtype":"success","result":"done"}'
"#;

#[cfg(unix)]
#[tokio::test]
async fn an_adopted_spare_was_primed_at_spawn_so_the_prompt_goes_out_without_a_round_trip() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let log = std::env::temp_dir().join(format!("pandacode-warm-primed-{}.log", uuid::Uuid::new_v4()));
    let mut config = crate::providers::tests::config("claude");
    config.session_id = format!("warm-primed-{}", uuid::Uuid::new_v4());
    let mut command = Command::new("/bin/sh");
    command.args(["-c", SLOW_INIT, "sh"]).arg(&log).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = command.spawn().unwrap();
    prime(&mut child).await.unwrap();
    let born = std::time::Instant::now();
    pool().spares.insert(config.session_id.clone(), Spare { key: key(&config, &[]), child, group: ProcessGroup::register(None), server: None, connection: None, born, touched: born });
    // The user is still typing while the CLI answers `initialize`.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&log).unwrap_or_default().contains("replied") {
        assert!(std::time::Instant::now() < deadline, "the spare answered its initialize");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (_input, receiver) = tokio::sync::mpsc::unbounded_channel();
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = events.clone();
    let sink: Sink = Arc::new(move |event| seen.lock().unwrap().push(event));
    let pressed = std::time::Instant::now();
    let no_cold_launch = || panic!("the warm run must bypass cold launch preparation");
    let result = run_inner_reporting(config.clone(), sink, receiver, None, Some(&no_cold_launch)).await;
    let elapsed = pressed.elapsed();
    let lines: Vec<String> = std::fs::read_to_string(&log).unwrap().lines().map(str::to_owned).collect();
    let _ = std::fs::remove_file(&log);
    assert_eq!(result, Ok(()), "{:?}", events.lock().unwrap().iter().map(|e| (&e.kind, &e.text)).collect::<Vec<_>>());
    assert!(!waiting(&config.session_id), "the spare was adopted");
    assert_eq!(lines.len(), 3, "one initialize, its reply, then the prompt: {lines:?}");
    assert!(lines[0].contains("\"subtype\":\"initialize\""), "{lines:?}");
    assert_eq!(lines[1], "replied");
    let prompt: Value = serde_json::from_str(&lines[2]).unwrap();
    assert_eq!((prompt["type"].as_str(), prompt["message"]["content"].as_str()), (Some("user"), Some("Explain this project")), "the prompt follows, never a second initialize");
    // The second-long `initialize` was paid while typing, not after Enter.
    assert!(elapsed < Duration::from_millis(800), "the adopted spare waited on initialize again: {elapsed:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_mismatched_or_exited_warm_agent_is_discarded() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let spawn = || {
        let mut command = Command::new("sleep");
        command.arg("30").kill_on_drop(true);
        let child = command.spawn().unwrap();
        let group = ProcessGroup::register(None);
        (child, group)
    };
    let (child, group) = spawn();
    pool().spares.insert("warm-test".into(), Spare { key: "launch-a".into(), child, group, server: None, connection: None, born: std::time::Instant::now(), touched: std::time::Instant::now() });
    assert!(take("warm-test", || Some("launch-b".into())).is_none(), "a different launch starts cold");
    assert!(!waiting("warm-test"), "and the stale agent is gone");
    let (child, group) = spawn();
    pool().spares.insert("warm-test".into(), Spare { key: "launch-a".into(), child, group, server: None, connection: None, born: std::time::Instant::now(), touched: std::time::Instant::now() });
    let mut adopted = take("warm-test", || Some("launch-a".into())).expect("the matching agent is adopted");
    adopted.child.kill().await.unwrap();
    let (mut child, group) = spawn();
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    pool().spares.insert("warm-test".into(), Spare { key: "launch-a".into(), child, group, server: None, connection: None, born: std::time::Instant::now(), touched: std::time::Instant::now() });
    assert!(take("warm-test", || panic!("should not read launch settings for a dead process")).is_none(), "an agent that exited is never adopted");
    discard("warm-test");
}

#[test]
fn a_turn_with_an_attached_skill_never_adopts_a_spare() {
    let base = crate::providers::tests::config("claude");
    assert!(may_adopt(&base));
    let skilled = RunConfig { skill: Some(("review".into(), PathBuf::from("/skills/review"))), ..base.clone() };
    assert!(!may_adopt(&skilled));
}

#[cfg(unix)]
#[tokio::test]
async fn take_for_run_retires_the_spare_when_a_skill_is_attached() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let mut config = crate::providers::tests::config("claude");
    config.session_id = format!("warm-skill-{}", uuid::Uuid::new_v4());
    let mut command = Command::new("sleep");
    command.arg("30").kill_on_drop(true);
    let child = command.spawn().unwrap();
    // Keyed exactly as the skill-free launch, so only the skill guard can refuse it.
    let spare_key = key(&config, &[]);
    pool().spares.insert(config.session_id.clone(), Spare { key: spare_key, child, group: ProcessGroup::register(None), server: None, connection: None, born: std::time::Instant::now(), touched: std::time::Instant::now() });
    config.skill = Some(("review".into(), PathBuf::from("/skills/review")));
    assert!(take_for_run(&config, None).is_none(), "the skill's per-turn checks run on a cold launch");
    assert!(!waiting(&config.session_id), "the refused spare is retired, not left idle");
    discard(&config.session_id);
}

/// A spare keyed outside any launch scope (`isolated: false`) is never adopted by an
/// unattended run while computer use is on: that run must start isolated. An attended run
/// adopts the same spare.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_unattended_run_never_adopts_a_spare_keyed_unisolated_while_computer_use_is_on() {
    let _serial = super::super::concurrent_process_tests::process_test_lock().lock().await;
    let mut config = crate::providers::tests::config("claude");
    config.session_id = format!("warm-forced-{}", uuid::Uuid::new_v4());
    let park = |config: &RunConfig| {
        let mut command = Command::new("sleep");
        command.arg("30").kill_on_drop(true);
        let child = command.spawn().unwrap();
        let spare_key = key(config, &[]);
        pool().spares.insert(config.session_id.clone(), Spare { key: spare_key, child, group: ProcessGroup::register(None), server: None, connection: None, born: std::time::Instant::now(), touched: std::time::Instant::now() });
    };
    crate::disclaim::set_computer_use(Some(true));
    park(&config);
    let unattended = crate::disclaim::launching_as(true, || take_for_run(&config, None));
    let refused_left_idle = waiting(&config.session_id);
    park(&config);
    let attended = crate::disclaim::launching_as(false, || take_for_run(&config, None));
    crate::disclaim::set_computer_use(None);
    discard(&config.session_id);
    assert!(unattended.is_none(), "an unattended run starts cold and isolated");
    assert!(!refused_left_idle, "the unisolated spare is retired, never handed to a later run");
    attended.expect("an attended run adopts the same spare").child.kill().await.unwrap();
}

#[test]
fn editing_a_project_config_file_changes_the_warm_launch_key() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-config-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    let mut config = crate::providers::tests::config("claude");
    config.cwd = root.clone();
    let key = || key_with_disabled(&config, &[], "", &Default::default(), &[], None);
    let absent = key();
    assert_eq!(absent, key());
    for name in PROJECT_CONFIG_FILES {
        let path = root.join(name);
        let file = std::fs::File::create(&path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        let created = key();
        assert_ne!(created, absent, "{name}: created");
        assert_eq!(created, key(), "{name}: stable");
        file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_005)).unwrap();
        let touched = key();
        assert_ne!(touched, created, "{name}: mtime");
        std::fs::write(&path, "edited").unwrap();
        assert_ne!(key(), touched, "{name}: len");
        assert_eq!(miss(true, &created, &key(), Duration::from_secs(1)).as_deref(), Some("changed: projectConfig"));
        std::fs::remove_file(&path).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

fn computer_base() -> ToolHost {
    ToolHost {
        tools: vec![json!({"type":"function","name":"pandacode_title","inputSchema":{"type":"object"}})],
        approval_tools: Default::default(),
        handler: std::sync::Arc::new(|_, _| Box::pin(async { Ok(json!(null)) })),
    }
}

fn computer_tool(tools: &[Value]) -> bool {
    tools.iter().any(|tool| tool["name"].as_str().is_some_and(|name| name.starts_with("pandacode_computer_")))
}

#[test]
fn an_attended_computer_turn_adopts_its_prewarmed_spare() {
    let config = crate::providers::tests::config("claude");
    let (spare, turn) = crate::computer::tools::spare_and_turn_tools(computer_base(), true);
    assert!(computer_tool(&spare), "the spare lists the computer tools the turn will have");
    assert_eq!(key(&config, &spare), key(&config, &turn));
    // Any other tool change still starts cold.
    let mut other = turn.clone();
    other.push(json!({"type":"function","name":"pandacode_other"}));
    assert_ne!(key(&config, &spare), key(&config, &other));
}

#[test]
fn an_unattended_turn_has_no_computer_tools_and_never_adopts_a_computer_spare() {
    let config = crate::providers::tests::config("claude");
    let (spare, turn) = crate::computer::tools::spare_and_turn_tools(computer_base(), false);
    assert!(!computer_tool(&turn));
    assert_ne!(key(&config, &spare), key(&config, &turn));
}
