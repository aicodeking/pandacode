use super::*;

fn info(id: &str, order: u64) -> TerminalInfo {
    TerminalInfo {
        id: id.into(),
        title: "zsh".into(),
        cwd: "/tmp".into(),
        session_id: None,
        kind: "shell",
        running: true,
        exit_code: None,
        order,
    }
}

#[test]
fn terminal_output_reads_pages_at_increasing_offsets() {
    let mut log = OutputLog::new(info("a", 0), 64);
    log.push("hello ");
    log.push("world");
    let first = log.read(0, 1024);
    assert_eq!((first.data.as_str(), first.next, first.dropped, first.exited), ("hello world", 11, 0, false));
    assert_eq!(log.read(first.next, 1024).data, "");
    let page = log.read(0, 5);
    assert_eq!((page.data.as_str(), page.next), ("hello", 5));
    assert_eq!(log.read(page.next, 1024).data, " world");
    // An offset from before a restart resumes at the end.
    assert_eq!(log.read(999, 1024).next, 11);
}

#[test]
fn terminal_output_evicts_the_oldest_bytes_and_reports_what_was_missed() {
    let mut log = OutputLog::new(info("a", 0), 8);
    log.push("0123456789");
    assert_eq!(log.start, 2);
    let chunk = log.read(0, 1024);
    assert_eq!((chunk.data.as_str(), chunk.dropped, chunk.next), ("23456789", 2, 10));
    log.push("ab");
    assert_eq!(log.read(10, 1024).data, "ab");
    assert_eq!(log.read(10, 1024).dropped, 0);
}

#[test]
fn terminal_output_never_splits_a_codepoint() {
    // Eviction drops the rest of a codepoint it cut into.
    let mut log = OutputLog::new(info("a", 0), 5);
    log.push("aé€b"); // 1 + 2 + 3 + 1 bytes
    let chunk = log.read(0, 1024);
    assert!(chunk.data == "€b" && chunk.next == 7, "{chunk:?}");
    // Pages end before a codepoint that does not fit, and a mid-codepoint offset skips ahead.
    let mut log = OutputLog::new(info("a", 0), 64);
    log.push("é€");
    let page = log.read(0, 4);
    assert_eq!((page.data.as_str(), page.next), ("é", 2));
    assert_eq!(log.read(1, 1024).data, "€");
    assert_eq!(log.read(3, 1024), OutputChunk { data: String::new(), next: 5, dropped: 0, exited: false, exit_code: None });
}

#[test]
fn terminal_output_budget_counts_json_escapes() {
    let mut log = OutputLog::new(info("a", 0), 64);
    log.push("\u{1b}[1mA");
    // ESC costs six bytes once escaped, so a seven-byte budget takes it and "[" only.
    let page = log.read(0, 7);
    assert_eq!((page.data.as_str(), page.next), ("\u{1b}[", 2));
    let json = serde_json::to_string(&log.read(0, 1024).data).unwrap();
    assert!(json.len() - 2 <= 1024);
}

#[test]
fn terminal_output_reports_the_exit_only_after_the_last_byte() {
    let mut log = OutputLog::new(info("a", 0), 64);
    log.push("bye");
    log.info.running = false;
    log.info.exit_code = Some(3);
    let partial = log.read(0, 2);
    assert!(!partial.exited && partial.exit_code.is_none());
    let last = log.read(partial.next, 1024);
    assert!(last.exited && last.exit_code == Some(3) && last.data == "e");
    let json = serde_json::to_value(&last).unwrap();
    assert_eq!(json["exitCode"], 3);
    assert_eq!(json["next"], 3);
}

#[test]
fn terminal_output_keeps_only_the_newest_exited_logs() {
    let mut logs = HashMap::new();
    for order in 0..5u64 {
        let mut log = OutputLog::new(info(&format!("t{order}"), order), 8);
        log.info.running = order == 0;
        logs.insert(log.info.id.clone(), log);
    }
    prune_exited(&mut logs, 2);
    let mut kept: Vec<_> = logs.keys().cloned().collect();
    kept.sort();
    assert_eq!(kept, ["t0", "t3", "t4"]);
}

#[test]
fn terminal_output_list_and_read_use_the_shared_registry() {
    let id = "output-registry-test";
    log_start(id, Path::new("/work"), "zsh".into(), "shell", None);
    assert_eq!(log_output(id, "ls\r\n"), Some(4));
    assert_eq!(log_output("output-registry-missing", "x"), None);
    tag_output(id, "session-1");
    let listed = output_list().into_iter().find(|info| info.id == id).unwrap();
    assert_eq!(listed.session_id.as_deref(), Some("session-1"));
    assert!(listed.running);
    let value = serde_json::to_value(&listed).unwrap();
    assert_eq!(value["cwd"], "/work");
    assert!(value.get("order").is_none() && value.get("exitCode").is_none());
    assert_eq!(read_output(id, 0, 1024).unwrap().data, "ls\r\n");
    output_logs().remove(id);
    assert!(read_output(id, 0, 1024).is_err());
}
