use super::*;

#[test]
fn index_and_scan_agree_on_tricky_patterns() {
    let repo = Repo::new();
    repo.write("a.txt", "Task\nta\u{17F}\u{212A}\nnone\nhéllo wörld\nabc123xyz\n");
    repo.write("b.rs", "fn task_runner() {}\n// ABC\n");
    for pattern in ["task", "Task", "(?i)TASK", "abc|nomatch", r"abc\d+xyz", "héllo", r"\bfn\b", "^$", r"\w+", "ab", "[a-c]{3}", "(abc)+", "x?y?z?", r"ta\S+", "wörld$", r"\Atask", r"abc\s*\z"] {
        both(&repo.0, pattern);
    }
    assert_eq!(both(&repo.0, "task"), pairs(&[("a.txt", 1), ("a.txt", 2), ("b.rs", 1)]));
}

#[test]
fn the_oracle_helper_sees_past_the_recording_cap() {
    let repo = Repo::new();
    repo.write("many.txt", "x\n".repeat(3_000));
    assert_eq!(both(&repo.0, "x").len(), 3_000);
    assert_eq!(repo.explore(json!({"search":["x"]}))["search"][0]["matches"], 3_000);
}

#[test]
fn edits_deletes_and_renames_show_in_the_next_query() {
    let repo = Repo::new();
    repo.write("a.rs", "needle one\n");
    repo.write("b.rs", "hay\n");
    assert_eq!(both(&repo.0, "needle"), pairs(&[("a.rs", 1)]));

    repo.write("b.rs", "hay\nneedle two\n");
    assert_eq!(both(&repo.0, "needle"), pairs(&[("a.rs", 1), ("b.rs", 2)]));

    // Same size and, on a coarse clock, the same stamp: only the racy check sees this.
    repo.write("a.rs", "noodle one\n");
    assert_eq!(both(&repo.0, "needle"), pairs(&[("b.rs", 2)]));
    assert_eq!(both(&repo.0, "noodle"), pairs(&[("a.rs", 1)]));

    fs::rename(repo.0.join("b.rs"), repo.0.join("c.rs")).unwrap();
    assert_eq!(both(&repo.0, "needle"), pairs(&[("c.rs", 2)]));

    fs::remove_file(repo.0.join("c.rs")).unwrap();
    assert!(both(&repo.0, "needle").is_empty());
}

#[test]
fn walker_respects_gitignore_binary_large_and_secrets() {
    let repo = skipped_files_repo();
    let found: Vec<String> = both(&repo.0, "needle").into_iter().map(|hit| hit.0).collect();
    assert_eq!(found, [".github/ci.yml", "keep.rs", "latin1.txt"]);
}

#[test]
fn an_empty_lookup_names_what_was_skipped_and_why() {
    let repo = skipped_files_repo();
    for args in [json!({"search":["absent_token"]}), json!({"symbols":["absent_token"]}), json!({"search":["needle","absent_token"]})] {
        let reply = repo.explore(args);
        let skipped = &reply["coverage"]["skipped"];
        assert_eq!(skipped["large"], json!({"count":1,"first":["big.txt"]}), "{reply}");
        assert_eq!(skipped["secret"]["count"], 3);
        assert!(skipped["secret"]["first"].as_array().unwrap().contains(&json!(".ssh/")), "a folder is marked as one");
        assert_eq!(skipped["excluded"], json!({"count":1,"first":["node_modules/"]}));
        // Never the `.git` folder, which is not a finding.
        assert!(!reply.to_string().contains("\".git\""));
    }
    let scanned = repo.explore(json!({"search":["needle","absent_token"]}));
    assert_eq!(scanned["coverage"]["skipped"]["binary"], json!({"count":2}), "two `.bin` files: counted, not named");
}

#[test]
fn a_lookup_with_answers_counts_secret_files_and_names_nothing() {
    let repo = skipped_files_repo();
    // Secret files skipped are always counted, so a hidden file is never mistaken for none.
    let reply = repo.explore(json!({"search":["needle"]}));
    assert_eq!(reply["coverage"], json!({"skipped":{"secret":{"count":3}}}), "{reply}");
    assert!(!reply.to_string().contains("big.txt"));
    // A glob makes the scope worth stating.
    let globbed = repo.explore(json!({"search":["needle"],"glob":["*.rs"]}));
    assert_eq!(globbed["coverage"], json!({"files":6,"files_in_scope":1,"skipped":{"secret":{"count":3}}}));
    let clean = Repo::new();
    clean.write("a.rs", "needle");
    assert!(clean.explore(json!({"search":["needle"]})).get("coverage").is_none());
}

#[test]
fn skipped_media_is_counted_but_not_named() {
    let repo = Repo::new();
    repo.write("logo.png", b"\x89PNG\0");
    repo.write("data.dat", b"a\0b");
    let reply = repo.explore(json!({"search":["absent_token"]}));
    assert_eq!(reply["coverage"]["skipped"]["binary"], json!({"count":2,"first":["data.dat"]}), "{reply}");
}

#[test]
fn example_env_files_are_searched_and_real_ones_named_when_a_lookup_is_empty() {
    let repo = Repo::new();
    for path in [".env.sample", ".env.example", ".env.template", ".env.dist", ".env.test", ".env.development", "src/vs/platform/secrets/common/secrets.ts", "config/secrets/prod.yaml"] {
        repo.write(path, "DATABASE_URL=needle\n");
    }
    let found = repo.explore(json!({"search":["DATABASE_URL"]}));
    assert_eq!(shown_paths(&found["search"][0]), [".env.dist", ".env.example", ".env.sample", ".env.template", "src/vs/platform/secrets/common/secrets.ts"]);
    let strict = repo.strict(json!({"search":["DATABASE_URL"]}));
    assert_eq!(shown_paths(&strict["search"][0]), [".env.dist", ".env.example", ".env.sample", ".env.template"]);
    let empty = repo.explore(json!({"search":["NOT_THERE"]}));
    let refused = empty["coverage"]["skipped"]["secret"]["first"].as_array().unwrap();
    for name in [".env.test", ".env.development", "config/secrets/prod.yaml"] {
        assert!(refused.contains(&json!(name)), "{name} in {empty}");
    }
}

#[test]
fn a_call_cut_short_names_what_was_skipped_even_with_answers() {
    let repo = skipped_files_repo();
    // Cut once and then free to run, so the walk still reaches every file it reports.
    let stopped = Arc::new(AtomicBool::new(true));
    let limit = Limit::new(stopped.clone());
    assert!(limit.expired());
    stopped.store(false, Ordering::Relaxed);
    let reply = run_with(&repo.0, &json!({"search":["needle"]}), false, limit, Policy::NeverIndex).unwrap();
    assert_eq!(reply["incomplete"], true);
    assert_eq!(reply["search"][0]["files"], 3);
    assert_eq!(reply["coverage"]["skipped"]["large"], json!({"count":1,"first":["big.txt"]}));
}

#[test]
fn the_two_secret_rules_differ_only_on_names_that_are_not_clear_credentials() {
    let repo = Repo::new();
    for path in ["src/secret_store.rs", ".eslintrc.json", ".env", "secrets.yaml", "plain.rs"] {
        repo.write(path, "needle\n");
    }
    let paths = |reply: &Value| shown_paths(&reply["search"][0]);
    assert_eq!(paths(&repo.explore(json!({"search":["needle"]}))), [".eslintrc.json", "plain.rs", "src/secret_store.rs"]);
    assert_eq!(paths(&repo.strict(json!({"search":["needle"]}))), ["plain.rs"]);
    assert_eq!(repo.explore(json!({"read":["src/secret_store.rs"]}))["read"][0]["text"], "1:needle\n");
    assert!(repo.strict(json!({"read":["src/secret_store.rs"]}))["read"][0]["error"].as_str().unwrap().contains("credentials"));
    assert!(repo.explore(json!({"read":[".env"]}))["read"][0]["error"].as_str().unwrap().contains("credentials"));
}

#[test]
fn a_stray_gitignore_above_a_folder_with_no_repository_hides_nothing() {
    let outer = scratch_dir("pandacode-explore-outer");
    fs::create_dir_all(outer.join("project")).unwrap();
    fs::write(outer.join(".gitignore"), "*\n").unwrap();
    fs::write(outer.join("project/.gitignore"), "own.txt\n").unwrap();
    fs::write(outer.join("project/a.rs"), "needle\n").unwrap();
    fs::write(outer.join("project/own.txt"), "needle\n").unwrap();
    let reply = run(&outer.join("project"), &json!({"search":["needle"]})).unwrap();
    assert_eq!(reply["search"][0]["files"], 1, "{reply}");
    assert_eq!(shown_paths(&reply["search"][0]), ["a.rs"]);
    fs::remove_dir_all(outer).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinks_are_neither_followed_nor_read() {
    let repo = Repo::new();
    let outside = Repo::new();
    outside.write("notes.txt", "needle");
    repo.write("real.txt", "needle");
    std::os::unix::fs::symlink(outside.0.join("notes.txt"), repo.0.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(&outside.0, repo.0.join("dir")).unwrap();
    std::os::unix::fs::symlink(repo.0.join(".env"), repo.0.join("hidden_env")).unwrap();
    repo.write(".env", "needle");
    assert_eq!(both(&repo.0, "needle"), pairs(&[("real.txt", 1)]));
    let reply = repo.explore(json!({"read":["link.txt","dir/notes.txt","hidden_env","real.txt"]}));
    let reads = reply["read"].as_array().unwrap();
    assert!(reads[0]["error"].as_str().unwrap().contains("outside"), "{reply}");
    assert!(reads[1]["error"].as_str().unwrap().contains("outside"), "{reply}");
    assert!(reads[2]["error"].as_str().unwrap().contains("credentials"), "{reply}");
    assert_eq!(reads[3]["text"], "1:needle\n");
}

#[cfg(unix)]
#[test]
fn a_fifo_does_not_hang_a_call() {
    let repo = Repo::new();
    repo.write("real.rs", "#[test]\nfn a() {}\n");
    let status = std::process::Command::new("mkfifo").arg(repo.0.join("pipe.rs")).status().unwrap();
    assert!(status.success());
    let root = repo.0.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(run(&root, &json!({"read":["pipe.rs"],"outline":["pipe.rs"],"tests_for":["pipe.rs"],"search":["fn"]}))));
    let reply = receiver.recv_timeout(Duration::from_secs(20)).expect("a FIFO must not block a call").unwrap();
    assert!(reply["read"][0]["error"].as_str().unwrap().contains("regular"), "{reply}");
    assert!(reply["outline"][0]["error"].as_str().unwrap().contains("regular"), "{reply}");
}

#[test]
fn explicit_paths_refuse_escapes_and_secrets_per_item() {
    let repo = Repo::new();
    repo.write("ok.rs", "fn a() {}\n");
    repo.write(".env", "TOKEN=x\n");
    repo.write(".git/config", "x");
    repo.write("server.key", "x");
    repo.write("zero.bin", b"a\0b");
    let reply = repo.explore(json!({"read":["../x",".env",".git/config","server.key","gone.rs","zero.bin","ok.rs",".","ok.rs:5-1","ok.rs:9","ok.rs#nope"]}));
    let reads = reply["read"].as_array().unwrap();
    for (at, expected) in [(0, "inside"), (1, "credentials"), (2, "credentials"), (3, "credentials"), (4, "not found"), (5, "Binary"), (7, "folder"), (8, "range"), (9, "past the end"), (10, "No definition")] {
        assert!(reads[at]["error"].as_str().is_some_and(|error| error.contains(expected)), "{at}: {}", reads[at]);
    }
    assert_eq!(reads[6]["text"], "1:fn a() {}\n");
    assert!(!reply.to_string().contains("TOKEN"));
    // A bad item never fails the batch, and an outline shares the rules.
    let reply = repo.explore(json!({"outline":["ok.rs",".env"],"search":["(","fn"]}));
    assert!(reply["outline"][1]["error"].is_string());
    assert!(reply["search"][0]["error"].as_str().unwrap().contains("Invalid regular"));
    assert_eq!(reply["search"][1]["matches"], 1);
}

#[test]
fn only_bad_patterns_still_get_their_own_answers() {
    let repo = Repo::new();
    repo.write("a.rs", "x\n");
    let reply = repo.explore(json!({"search":["(", "a\\nb"],"symbols":[" "],"read":["a.rs"]}));
    assert!(reply["search"][0]["error"].as_str().unwrap().contains("Invalid regular"));
    assert!(reply["search"][1]["error"].as_str().unwrap().contains("within one line"));
    assert!(reply["symbols"][0]["error"].is_string());
    assert_eq!(reply["read"][0]["text"], "1:x\n");
    assert!(reply.get("coverage").is_none());
}

#[test]
fn too_broad_a_root_is_refused_for_every_rule() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().last().unwrap();
    assert!(run(parent, &json!({"read":["etc/hosts"]})).unwrap_err().contains("too broad"));
    assert!(run_checked(parent, &json!({"search":["x"]}), true, Arc::default()).unwrap_err().contains("too broad"));
}
