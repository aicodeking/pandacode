use super::*;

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
