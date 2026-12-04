use super::*;

#[test]
fn names_and_limits_are_checked() {
    for good in ["ab", "run-e2e-subset", "0x", &"a".repeat(48)] {
        assert!(valid_name(good), "{good}");
    }
    for bad in ["a", "-ab", "Ab", "a_b", "a b", "../x", &"a".repeat(49), ""] {
        assert!(!valid_name(bad), "{bad}");
    }
    let dir = temp();
    let mut long = draft("ok-name", "echo hi", vec![param("Bad", false), param("x", false), param("x", false)]);
    long.description = "d".repeat(301);
    long.when = String::new();
    let error = save(&dir.0, long, author("s"), 1).unwrap_err();
    for part in ["description is over 300", "when is empty", "param name \"Bad\"", "param x is listed twice"] {
        assert!(error.contains(part), "{error}");
    }
    let many = draft("ok-name", "echo hi", (0..9).map(|i| param(&format!("p{i}"), false)).collect());
    assert!(save(&dir.0, many, author("s"), 1).unwrap_err().contains("at most 8 params"));
    assert!(save(&dir.0, draft("ok-name", &"#".repeat(16 * 1024 + 1), Vec::new()), author("s"), 1).unwrap_err().contains("script is over 16 KB"));
    let mut slow = draft("ok-name", "echo hi", Vec::new());
    slow.timeout_secs = Some(10_000);
    assert_eq!(save(&dir.0, slow, author("s"), 1).unwrap().timeout_secs, 50);
}

#[test]
fn a_syntax_error_is_refused() {
    let dir = temp();
    let error = save(&dir.0, draft("broken", "if then fi (", Vec::new()), author("s"), 1).unwrap_err();
    assert!(error.starts_with("The script has a syntax error"), "{error}");
    assert!(store::load(&dir.0, "broken").is_none());
}

#[test]
fn saving_again_bumps_the_version_and_keeps_the_author() {
    let dir = temp();
    let first = save(&dir.0, draft("build-it", "echo 1", Vec::new()), author("a"), 10).unwrap();
    assert_eq!((first.version, first.created_at, first.updated_by.is_none()), (1, 10, true));
    let second = save(&dir.0, draft("build-it", "echo 2", Vec::new()), author("b"), 20).unwrap();
    assert_eq!((second.version, second.created_at, second.updated_at), (2, 10, 20));
    assert_eq!(second.created_by.session_id, "a");
    assert_eq!(second.updated_by.unwrap().session_id, "b");
    assert_eq!(store::load(&dir.0, "build-it").unwrap().script, "echo 2");
    let file: Value = serde_json::from_str(&std::fs::read_to_string(dir.0.join("build-it.json")).unwrap()).unwrap();
    assert_eq!(file["timeoutSecs"], 50);
    assert_eq!(file["createdBy"]["harness"], "claude");
}

#[test]
fn a_project_tool_hides_a_global_one() {
    let base = temp();
    let global = store::scope_dir(&base.0, None).unwrap();
    let project = store::scope_dir(&base.0, Some("p1")).unwrap();
    save(&global, draft("lint-all", "echo global", Vec::new()), author("s"), 1).unwrap();
    save(&global, draft("only-global", "echo g", Vec::new()), author("s"), 1).unwrap();
    assert_eq!(resolve(&base.0, "p1", "lint-all").unwrap().unwrap().1, Scope::Global);
    save(&project, draft("lint-all", "echo project", Vec::new()), author("s"), 1).unwrap();
    let (found, scope) = resolve(&base.0, "p1", "lint-all").unwrap().unwrap();
    assert_eq!((found.script.as_str(), scope), ("echo project", Scope::Project));
    let names: Vec<(String, Scope)> = visible(&base.0, "p1").into_iter().map(|(t, _, s)| (t.name, s)).collect();
    assert_eq!(names, [("lint-all".to_owned(), Scope::Project), ("only-global".to_owned(), Scope::Global)]);
    assert!(store::scope_dir(&base.0, Some("../x")).is_err());
}

#[test]
fn args_reach_the_script_only_as_environment() {
    let dir = temp();
    let marker = dir.0.join("pwned");
    let mut found = tool("echo-arg", "printf '%s' \"$PC_VALUE\"");
    found.params = vec![param("value", true)];
    for value in [format!("$(touch {})", marker.display()), format!("; touch {}", marker.display()), format!("`touch {}`", marker.display())] {
        let outcome = run::execute(&dir.0, &found, &json!({"value": value}), &AtomicBool::new(false));
        let reply = outcome.reply.unwrap();
        assert_eq!(reply["stdout"], value);
        assert_eq!(reply["exit"], 0);
    }
    assert!(!marker.exists(), "an argument was executed");
}

#[test]
fn unknown_and_missing_params_are_refused_together() {
    let params = [param("target", true), param("filter", false)];
    let error = run::environment(&params, &json!({"other": "x"})).unwrap_err();
    assert!(error.contains("unknown param other") && error.contains("missing required param target") && error.contains("Params: target, filter?"), "{error}");
    assert!(run::environment(&params, &json!({"target": 1})).unwrap_err().contains("must be a string"));
    assert!(run::environment(&params, &json!({"target": "x".repeat(1001)})).unwrap_err().contains("at most 1000 bytes"));
    assert!(run::environment(&params, &json!({"target": "x".repeat(1000)})).is_ok());
    let env = run::environment(&params, &json!({"target": "a"})).unwrap();
    assert_eq!(env, [("PC_TARGET".to_owned(), "a".to_owned()), ("PC_FILTER".to_owned(), String::new())]);
    assert!(run::environment(&[], &json!(["x"])).is_err());
}

#[test]
fn a_stopped_task_never_spawns_the_script() {
    let dir = temp();
    let marker = dir.0.join("spawned");
    let absent = dir.0.join("absent");
    let mut found = tool("write-marker", ": > \"$PC_MARKER\"");
    found.params = vec![param("marker", true)];
    let stopped = AtomicBool::new(true);
    for root in [&dir.0, &absent] {
        let outcome = run::execute(root, &found, &json!({"marker": marker.to_str().unwrap()}), &stopped);
        assert_eq!(outcome.reply.unwrap_err(), "Task has stopped.");
        assert!(outcome.exit.is_none() && !outcome.timed_out);
        assert!(!marker.exists(), "a stopped task ran its script");
    }
}

#[test]
fn a_slow_script_is_stopped_at_its_timeout() {
    let dir = temp();
    let mut slow = tool("sleepy", "sleep 30");
    slow.timeout_secs = 1;
    let started = std::time::Instant::now();
    let outcome = run::execute(&dir.0, &slow, &Value::Null, &AtomicBool::new(false));
    let error = outcome.reply.unwrap_err();
    assert!(error.contains("timed out after 1 s (its timeoutSecs)") && !error.contains("fix:"), "{error}");
    assert!(outcome.exit.is_none() && outcome.timed_out && started.elapsed().as_secs() < 10);
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_a_saved_tool_call_stops_and_reaps_its_process_group() {
    use crate::providers::exit::{await_exits_in_checkout, pending_exits};
    use std::{sync::atomic::Ordering, time::Duration};

    let root = temp();
    let stopped = Arc::default();
    let (call, pid) = start_cancellable_script(&root.0, Arc::clone(&stopped)).await;
    let pending = || pending_exits().iter().any(|(_, cwd)| cwd.as_ref() == Some(&root.0));
    assert!(pending(), "an active script must keep its checkout busy");
    call.abort();
    assert!(call.await.is_err_and(|error| error.is_cancelled()));
    // If cleanup already finished (the test can be descheduled), the shell must be gone.
    if !pending() {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "checkout cleared before the shell was reaped");
    }
    tokio::time::timeout(Duration::from_secs(5), await_exits_in_checkout(&root.0))
        .await.expect("the canceled tool outlived its reap deadline").unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "the shell was not reaped");
    assert!(!group_alive(pid), "the canceled script left a live process in its group");
    assert!(!pending(), "checkout activity remained after reaping");
    assert!(!stopped.load(Ordering::SeqCst), "canceling one call stopped the task");
}

#[cfg(unix)]
#[tokio::test]
async fn a_saved_tool_retry_waits_for_the_cancelled_shell_to_be_reaped() {
    use std::time::Duration;

    let root = temp();
    let stopped = Arc::default();
    let retry = tool(
        "retry-script",
        r#"
read first_pid < first.pid || exit 2
if kill -0 "$first_pid" 2>/dev/null; then
    printf overlap
    exit 1
fi
printf reaped
"#,
    );
    let (call, _) = start_cancellable_script(&root.0, Arc::clone(&stopped)).await;
    call.abort();
    assert!(call.await.is_err_and(|error| error.is_cancelled()));
    let result = tokio::time::timeout(Duration::from_secs(5), run::execute_async(root.0.clone(), retry, Value::Null, stopped))
        .await.expect("the retry did not start after reaping");
    let reply = result.reply.unwrap();
    assert_eq!(reply["stdout"], "reaped", "{reply}");
    assert_eq!(result.exit, Some(0));
}

#[cfg(unix)]
#[test]
fn group_alive_distinguishes_live_processes_from_unreaped_zombies() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    // A pipe keeps the shell alive until we close it, without a timed sleep.
    let mut child = Command::new("sh").args(["-c", "read line"])
        .process_group(0).stdin(Stdio::piped()).spawn().unwrap();
    let id = child.id() as i32;
    let live = group_alive(id);
    drop(child.stdin.take());
    // Observe its exit without reaping it, so the zombie cannot disappear under ps.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let waited = unsafe { libc::waitid(libc::P_PID, id as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
    #[cfg(target_os = "linux")]
    let signal_sees_zombie = unsafe { libc::kill(-id, 0) == 0 };
    let zombie_is_live = group_alive(id);
    child.wait().unwrap();
    assert_eq!(waited, 0);
    assert!(live, "a running shell must be detected");
    #[cfg(target_os = "linux")]
    assert!(signal_sees_zombie, "signal 0 must still see the unreaped shell");
    assert!(!zombie_is_live, "an exited shell cannot run or hold output pipes open");
}

#[cfg(unix)]
#[test]
fn stop_kills_the_script_and_its_background_jobs() {
    let dir = temp();
    let script = tool("two-sleeps", "echo $$ > leader; sleep 30 & sleep 30");
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    let setter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let started = std::time::Instant::now();
    let outcome = run::execute(&dir.0, &script, &Value::Null, &stopped);
    setter.join().unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    assert_eq!(outcome.reply.unwrap_err(), "Task has stopped.");
    let leader: i32 = std::fs::read_to_string(dir.0.join("leader")).unwrap().trim().parse().unwrap();
    assert!(!group_alive(leader), "a sleep from the script's group is still running");
}

#[cfg(unix)]
#[test]
fn background_jobs_end_with_the_script() {
    let dir = temp();
    let script = tool("leaves-a-job", "echo $$ > leader; sleep 30 & echo done");
    let started = std::time::Instant::now();
    let reply = run::execute(&dir.0, &script, &Value::Null, &AtomicBool::new(false)).reply.unwrap();
    assert_eq!((reply["stdout"].as_str(), reply["exit"].as_i64()), (Some("done\n"), Some(0)));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    let leader: i32 = std::fs::read_to_string(dir.0.join("leader")).unwrap().trim().parse().unwrap();
    assert!(!group_alive(leader));
}
