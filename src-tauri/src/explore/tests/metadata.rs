use super::*;

/// Production-size repro: counting four million definitions must not retain four million.
#[test]
fn repeated_symbol_jobs_bound_retained_metadata_and_keep_exact_counts() {
    let repo = Repo::new();
    for at in 0..40 {
        repo.write(&format!("src/hit{at:02}.rs"), "fn hit() {}\n".repeat(5_000));
    }
    let jobs: Vec<_> = (0..20).map(|_| Job {
        pattern: plan::compile("hit", false).unwrap(),
        kind: Kind::Definition { name: "hit".into(), qualifier: None, folded: false },
    }).collect();
    let mut replies = Vec::new();
    for _ in 0..2 {
        let limit = Limit::lasting(std::time::Duration::from_secs(20), Arc::default());
        let snapshot = Snapshot::open(&repo.0, Policy::NeverIndex, false, &limit);
        let outcome = grep::run_jobs(&repo.0, &snapshot, &jobs, &Scope { allows: &|_| true, named_large: vec![] }, &limit);
        assert!(!limit.was_cut());
        let retained: usize = outcome.jobs.iter().map(|job| job.files.iter().map(|file| file.definitions.len()).sum::<usize>()).sum();
        assert!(retained <= 20 * 256, "retained {retained} definitions");
        let mut items = Vec::new();
        for job in outcome.jobs {
            assert_eq!(job.total_definitions, 200_000);
            assert_eq!(job.definition_files, 40);
            assert!(job.files.iter().all(|file| file.definition_count == 5_000));
            assert!(job.files.len() <= 512);
            assert!(job.files.iter().all(|file| file.definitions.len() <= 64));
            assert!(job.files.iter().map(|file| file.definitions.len()).sum::<usize>() <= 256);
            items.push(symbols_item("hit", job));
        }
        let mut reply = Map::new();
        shape::assemble(items, BUDGET - REPLY_FIELDS, &mut reply);
        for item in reply["symbols"].as_array().unwrap() {
            assert_eq!(item["definitions"], 200_000);
            assert!(item["omitted_lines"].as_u64().unwrap() > 199_000);
        }
        replies.push(reply);
    }
    assert_eq!(replies[0], replies[1]);
}

#[test]
fn search_metadata_caps_keep_late_definitions_and_exact_outside_totals() {
    let repo = Repo::new();
    for at in 0..600 {
        repo.write(&format!("inside/a{at:03}.rs"), "hit();\nhit();\n");
        repo.write(&format!("outside/a{at:03}.rs"), "hit();\nhit();\nhit();\n");
    }
    repo.write("inside/z.rs", "fn hit() {}\n");
    let jobs = [Job { pattern: plan::compile("hit", false).unwrap(), kind: Kind::Search { context: 0 } }];
    let mut replies = Vec::new();
    for _ in 0..2 {
        let limit = limit();
        let snapshot = Snapshot::open(&repo.0, Policy::NeverIndex, false, &limit);
        let mut outcome = grep::run_jobs(&repo.0, &snapshot, &jobs, &Scope { allows: &|path| path.starts_with("inside/"), named_large: vec![] }, &limit);
        let result = outcome.jobs.pop().unwrap();
        assert!(result.files.len() <= 512, "retained {} files", result.files.len());
        assert!(result.outside.len() <= 64);
        assert_eq!(result.total_files, 601);
        assert_eq!(result.outside_files, 600);
        assert_eq!(result.outside_matches, 1_800);
        assert_eq!(&*result.files[0].path, "inside/z.rs");
        assert_eq!(&*result.outside[0].path, "outside/a000.rs");
        let item = search_item("hit", result, 0);
        assert_eq!(item.head["files"], 601);
        assert_eq!(item.head["matches"], 1_201);
        assert_eq!(item.head["outside_glob"], json!({"files":600,"matches":1_800}));
        assert_eq!(item.total_files, 601);
        let mut reply = Map::new();
        shape::assemble(vec![item], BUDGET, &mut reply);
        let shown = &reply["search"][0];
        let more = shown["more_files"].as_str().unwrap();
        let (named, remaining) = if let Some((names, tail)) = more.rsplit_once(", and ") {
            (names.matches("inside/").count(), tail.strip_suffix(" more").unwrap().parse::<usize>().unwrap())
        } else {
            (0, more.strip_suffix(" files").unwrap().parse::<usize>().unwrap())
        };
        assert_eq!(named + remaining, shown["omitted_files"].as_u64().unwrap() as usize, "{shown}");
        replies.push(reply);
    }
    assert_eq!(replies[0], replies[1]);
    let outside_only = repo.explore(json!({"search":"hit", "glob":"missing/**"}));
    assert_eq!(outside_only["search"][0]["outside_glob"]["files"], 1_201);
    assert_eq!(outside_only["search"][0]["outside_glob"]["matches"], 3_001);
    assert!(outside_only["search"][0]["outside_glob"]["hits"][0].as_str().unwrap().starts_with("inside/a000.rs:"));
}

#[test]
fn tests_for_metadata_caps_preserve_combined_ranking_and_exact_union_counts() {
    let repo = Repo::new();
    repo.write("src/billing.ts", "export const billing = 1;\n");
    for at in 0..600 {
        repo.write(&format!("tests/a{at:03}.ts"), "import billing from '../src/billing';\nbilling();\n");
        // Named-only tests overlap the named-and-mentioned set only in the winner below.
        repo.write(&format!("tests/n{at:03}.billing.test.ts"), "// unrelated\n");
    }
    repo.write("tests/z.billing.test.ts", "import billing from '../src/billing';\nbilling();\n");
    // Lots of non-test mentions must never evict a test candidate.
    for at in 0..600 {
        repo.write(&format!("src/a{at:03}.ts"), "billing();\n");
    }
    let limit = limit();
    let snapshot = Snapshot::open(&repo.0, Policy::NeverIndex, false, &limit);
    let jobs = [Job {
        pattern: plan::compile(&crate::workspace::whole_word_pattern("billing"), false).unwrap(),
        kind: Kind::Mention { stem: "billing".into(), target: repo.0.join("src/billing.ts") },
    }];
    let outcome = grep::run_jobs(&repo.0, &snapshot, &jobs, &Scope { allows: &|_| true, named_large: vec![] }, &limit);
    assert!(outcome.jobs[0].files.len() <= 512);
    assert_eq!(outcome.jobs[0].test_files, 601);
    assert_eq!(outcome.jobs[0].named_test_files, 1);
    assert_eq!(outcome.jobs[0].importing_test_files, 600);
    assert!(outcome.jobs[0].files.iter().all(|file| tests_for::is_test_path(&file.path)));
    let args = json!({"tests_for":"src/billing.ts"});
    let first = repo.explore(args.clone());
    let item = &first["tests_for"][0];
    assert_eq!(item["found"], 1_201, "{first}");
    assert_eq!(item["omitted_tests"], 1_181, "{first}");
    assert!(item["text"].as_str().unwrap().starts_with("tests/z.billing.test.ts (name, imports it, 2 mentions)"), "{first}");
    assert_eq!(first, repo.explore(args));
}

#[test]
fn symbol_metadata_caps_preserve_late_definitions_and_exact_empty_notes() {
    let repo = Repo::new();
    for at in 0..600 {
        repo.write(&format!("a{at:03}.txt"), "hit\n");
        repo.write(&format!("b{at:03}.rs"), "// hit\n");
    }
    let empty = repo.explore(json!({"symbols":"hit"}));
    assert!(empty["symbols"][0]["note"].as_str().unwrap().starts_with("Mentioned in 600 files of types with no definition lookup"), "{empty}");
    // A defining file must survive even if every earlier file merely mentions the name.
    repo.write("z.rs", "fn hit() {}\n");
    let defined = repo.explore(json!({"symbols":"hit"}));
    assert_eq!(defined["symbols"][0]["definitions"], 1, "{defined}");
    assert!(defined["symbols"][0]["text"].as_str().unwrap().starts_with("z.rs\n"), "{defined}");
    // With only supported files, the mentioned count still includes files beyond the cap.
    let supported = Repo::new();
    for at in 0..600 {
        supported.write(&format!("a{at:03}.rs"), "// hit\n");
    }
    let empty = supported.explore(json!({"symbols":"hit"}));
    assert!(empty["symbols"][0]["note"].as_str().unwrap().starts_with("Mentioned in 600 files, but no definition"), "{empty}");
}

#[test]
fn symbol_reads_include_object_defaults_and_inline_parameter_types() {
    let repo = Repo::new();
    for (path, text, end) in [
        ("default.js", "export const loadUser = (options = {}) =>\n  validate(options);\n", 2),
        ("typed.ts", "export function loadUser(input: {id: string}):\nUser {\n  return validate(input);\n}\n", 4),
    ] {
        repo.write(path, text);
        let reply = repo.explore(json!({"read":format!("{path}#loadUser")}));
        let read = &reply["read"][0];
        assert_eq!(read["from"], 1, "{reply}");
        assert_eq!(read["to"], end, "{reply}");
        assert!(read["text"].as_str().unwrap().contains("validate"), "{reply}");
    }
}

#[test]
fn symbol_reads_report_parser_limits_and_stops_honestly() {
    let repo = Repo::new();
    for (limit, expected) in [
        (Limit::with_parse_bytes(1), "time or memory limit"),
        (Limit::lasting(std::time::Duration::ZERO, Arc::default()), "time or memory limit"),
        (Limit::new(Arc::new(AtomicBool::new(true))), "Task has stopped."),
    ] {
        let ctx = Ctx { root: &repo.0, given: &repo.0, strict: false, limit: &limit, policy: Policy::NeverIndex };
        let step = named::ReadStep::Symbol { path: "a.rs".into(), text: "fn run() {}\n".into(), name: "run".into() };
        let item = named::read_item(&ctx, "a.rs#run", step);
        assert!(item.head["error"].as_str().unwrap().contains(expected), "{:?}", item.head);
    }
    repo.write("blank.js", "\n".repeat(1_048_576));
    let reply = repo.explore(json!({"read":"blank.js#run"}));
    assert_eq!(reply["incomplete"], true, "{reply}");
    assert!(reply["read"][0]["error"].as_str().unwrap().contains("time or memory limit"), "{reply}");
}

#[test]
fn qualified_definition_searches_keep_exact_counts_and_retention_caps() {
    let repo = Repo::new();
    repo.write("runs.rs", format!("impl Runner {{\n{}}}\n", "fn run() {}\n".repeat(80_000)));
    let limit = limit();
    let snapshot = Snapshot::open(&repo.0, Policy::NeverIndex, false, &limit);
    let jobs: Vec<_> = ["Runner", "Missing"].into_iter().map(|qualifier| Job {
        pattern: plan::compile("run", false).unwrap(),
        kind: Kind::Definition { name: "run".into(), qualifier: Some(qualifier.into()), folded: false },
    }).collect();
    let result = grep::run_jobs(&repo.0, &snapshot, &jobs, &Scope { allows: &|_| true, named_large: vec![] }, &limit);
    assert!(!limit.was_cut());
    assert_eq!(result.jobs[0].total_definitions, 80_000);
    assert_eq!(result.jobs[0].files[0].definition_count, 80_000);
    assert_eq!(result.jobs[0].files[0].definitions.len(), 64);
    assert_eq!(result.jobs[1].total_definitions, 80_000);
    assert!(result.jobs[1].unqualified_fallback);
    assert_eq!(result.jobs[1].files[0].definitions.len(), 64);
}

#[test]
fn optional_null_arguments_are_absent_but_invalid_types_still_fail() {
    let repo = Repo::new();
    repo.write("a.rs", "fn needle() {}\n");
    let found = repo.explore(json!({"search":["needle"],"context":null,"glob":null,"case_sensitive":null,"outline":null,"read":null}));
    assert_eq!(found["search"][0]["matches"], 1);
    assert!(found.get("incomplete").is_none());
    assert!(run(&repo.0, &json!({"search":["needle"],"context":"bad"})).is_err());
}

#[test]
fn receiver_definitions_and_unqualified_fallback_are_actionable() {
    for (path, text, qualified) in [
        ("a.go", "func (s *Server) Run() {}\n", "Server.Run"),
        ("a.cpp", "void A::method() {}\n", "A::method"),
        ("a.kt", "fun Foo.bar() {}\n", "Foo.bar"),
        ("a.rb", "def Foo.bar\nend\n", "Foo.bar"),
    ] {
        let repo = Repo::new();
        repo.write(path, text);
        let found = repo.explore(json!({"symbols":[qualified],"read":[format!("{path}#{qualified}")]}));
        assert_eq!(found["symbols"][0]["definitions"], 1, "{found}");
        assert!(found["symbols"][0].get("note").is_none(), "{found}");
        assert!(found["read"][0]["text"].as_str().unwrap().contains(text.lines().next().unwrap()), "{found}");
    }
    let repo = Repo::new();
    repo.write("a.rs", "fn run() {}\n");
    let found = repo.explore(json!({"symbols":["Other.run"],"read":["a.rs#Other.run"]}));
    assert_eq!(found["symbols"][0]["definitions"], 1, "{found}");
    assert_eq!(found["symbols"][0]["note"], "No definition qualified by Other; showing unqualified run definitions.");
    let error = found["read"][0]["error"].as_str().unwrap();
    assert!(error.contains("No definition qualified by Other here; unqualified run"), "{error}");
    assert!(error.contains("1-1"), "{error}");
    // A qualified result anywhere suppresses fallback results from other files.
    repo.write("b.rs", "impl Other {\n fn run() {}\n}\n");
    let found = repo.explore(json!({"symbols":["Other.run"]}));
    assert_eq!(found["symbols"][0]["definitions"], 1, "{found}");
    assert_eq!(shown_paths(&found["symbols"][0]), ["b.rs"]);
    assert!(found["symbols"][0].get("note").is_none());
}

#[test]
fn cut_lookup_items_carry_partial_notes() {
    let repo = Repo::new();
    repo.write("a.rs", "fn needle() {}\n");
    let found = run_with(&repo.0, &json!({"search":["needle"],"symbols":["needle"]}), false,
        Limit::lasting(std::time::Duration::ZERO, Arc::default()), Policy::NeverIndex).unwrap();
    assert_eq!(found["incomplete"], true);
    for category in ["search", "symbols"] {
        assert!(found[category][0]["note"].as_str().is_some_and(|note| note.contains("Partial:")), "{found}");
    }
}

#[test]
fn partial_lookup_notes_only_mark_the_job_that_hit_a_parser_limit() {
    let repo = Repo::new();
    repo.write("small.txt", "needle\n");
    repo.write("dense.rs", format!("{}fn run() {{}}\n", "\n".repeat(500_000)));
    let found = repo.explore(json!({"search":["needle"],"symbols":["run"]}));
    assert_eq!(found["incomplete"], true, "{found}");
    assert!(found["symbols"][0]["note"].as_str().is_some_and(|note| note.contains("Partial:")), "{found}");
    assert_eq!(found["search"][0]["matches"], 1, "{found}");
    assert!(!found["search"][0]["note"].as_str().is_some_and(|note| note.contains("Partial:")), "{found}");
}

#[test]
fn dense_line_tables_produce_partial_searches_without_panicking() {
    let repo = Repo::new();
    repo.write("dense.txt", format!("{}needle\n", "\n".repeat(4 * 1024 * 1024)));
    let found = repo.explore(json!({"search":["needle"],"glob":["dense.txt"]}));
    assert_eq!(found["incomplete"], true, "{found}");
    assert!(found["search"][0]["note"].as_str().is_some_and(|note| note.contains("Partial:")), "{found}");
}
