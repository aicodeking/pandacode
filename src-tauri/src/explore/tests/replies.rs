use super::*;

#[test]
fn hits_are_grouped_by_file_and_enclosing_symbol() {
    let repo = Repo::new();
    repo.write("a.rs", "fn first() {\n    needle();\n    other();\n    needle();\n}\n\nfn second() {\n    needle();\n}\nneedle\n");
    let reply = repo.explore(json!({"search":["needle"],"context":1}));
    let result = &reply["search"][0];
    assert_eq!((result["matches"].as_u64(), result["files"].as_u64()), (Some(4), Some(1)));
    assert_eq!(result["text"], "a.rs\n@ first 1-5\n1-fn first() {\n2:needle();\n3-other();\n4:needle();\n5-}\n@ second 7-9\n7-fn second() {\n8:needle();\n9-}\n@ -\n10:needle\n");
}

#[test]
fn symbols_outline_and_ranges() {
    let repo = Repo::new();
    repo.write("src/a.rs", "pub struct Foo {\n    x: u8,\n}\nimpl Foo {\n    pub fn run(&self) {\n        self.x;\n    }\n}\n");
    repo.write("src/b.ts", "export function run(a: string) {\n}\nconst other = run('x');\n");
    let reply = repo.explore(json!({"symbols":["run","Foo::run","missing","run()","run(_:)"],"outline":["src/a.rs"],"read":["src/a.rs:2-3","src/a.rs#run","src/a.rs:7-","src/a.rs:7","src/a.rs#Foo::run"]}));
    let run = &reply["symbols"][0];
    assert_eq!(run["definitions"], 2);
    assert_eq!(run["text"], "src/a.rs\n5-7 pub fn run(&self) {\nsrc/b.ts\n1-2 export function run(a: string) {\n");
    assert_eq!(reply["symbols"][1]["definitions"], 1, "the qualifier narrows");
    assert_eq!(reply["symbols"][2]["definitions"], 0);
    assert_eq!(reply["symbols"][3]["definitions"], 2);
    assert_eq!(reply["symbols"][4]["definitions"], 2);
    let outline = reply["outline"][0]["text"].as_str().unwrap();
    assert_eq!(outline, "struct Foo 1-3\nimpl Foo 4-8\n  fn run 5-7\n");
    assert_eq!(reply["read"][0]["text"], "2:    x: u8,\n3:}\n");
    assert_eq!(reply["read"][1]["from"], 5);
    assert_eq!(reply["read"][1]["to"], 7);
    assert_eq!(reply["read"][2]["text"], "7:    }\n8:}\n");
    assert_eq!((reply["read"][3]["from"].as_u64(), reply["read"][3]["to"].as_u64()), (Some(1), Some(8)), "a location reads around it");
    assert_eq!(reply["read"][4]["from"], 5);
}

#[test]
fn deeply_nested_outlines_bound_retained_text_and_keep_exact_omissions() {
    let repo = Repo::new();
    let total_symbols = 8_000;
    let mut source: String = (0..total_symbols).map(|at| format!("fn f{at}() {{\n")).collect();
    source.push_str(&"}\n".repeat(total_symbols));
    let total_source_lines = source.lines().count();
    repo.write("nested.rs", &source);

    let limit = limit();
    let ctx = Ctx { root: &repo.0, given: &repo.0, strict: false, limit: &limit, policy: Policy::NeverIndex };
    let item = named::outline_item(&ctx, "nested.rs", named::outline_text(&ctx, "nested.rs"));
    assert!(!limit.was_cut());
    assert_eq!(item.total_lines, total_symbols);
    assert_eq!(item.head["total_lines"], total_source_lines);
    let shape::Body::Lines(lines) = &item.body else { panic!("expected outline lines") };
    let retained = lines.len();
    let retained_bytes: usize = lines.iter().map(|line| line.text.len()).sum();
    assert!(retained > named::MAX_OUTLINE_DEPTH && retained < total_symbols, "retained {retained} lines");
    assert!(retained_bytes <= named::MAX_OUTLINE_BYTES, "retained {retained_bytes} bytes");
    assert!(lines.iter().all(|line| line.text.bytes().take_while(|&byte| byte == b' ').count() <= 2 * named::MAX_OUTLINE_DEPTH));

    // Even when all retained lines fit, construction's dropped lines must be reported.
    let mut roomy = Map::new();
    assert!(shape::assemble(vec![item], 2 * named::MAX_OUTLINE_BYTES, &mut roomy));
    let outline = &roomy["outline"][0];
    assert_eq!(outline["text"].as_str().unwrap().lines().count(), retained);
    assert_eq!(outline["truncated"], true);
    assert_eq!(outline["omitted_lines"], total_symbols - retained);

    let reply = repo.explore(json!({"outline":"nested.rs"}));
    let outline = &reply["outline"][0];
    let shown = outline["text"].as_str().unwrap().lines().count();
    assert!(shown > 0 && shown < retained);
    assert_eq!(outline["truncated"], true);
    assert_eq!(shown + outline["omitted_lines"].as_u64().unwrap() as usize, total_symbols);
    assert!(reply.to_string().len() <= BUDGET);
}

#[test]
fn an_ambiguous_name_lists_its_ranges() {
    let repo = Repo::new();
    repo.write("a.rs", "impl A {\n    fn run() {}\n}\nimpl B {\n    fn run() {}\n}\n");
    let reply = repo.explore(json!({"read":["a.rs#run","a.rs#B::run"]}));
    assert_eq!(reply["read"][0]["ambiguous"], json!(["fn run 2-2", "fn run 5-5"]));
    assert!(reply["read"][0].get("text").is_none());
    assert_eq!(reply["read"][1]["text"], "5:    fn run() {}\n");
}

#[test]
fn a_definition_lookup_with_no_result_says_why() {
    let repo = Repo::new();
    repo.write("notes.lua", "function thing() end\n");
    repo.write("a.rs", "// other\n");
    repo.write("b.rs", "call(helper);\n");
    let reply = repo.explore(json!({"symbols":["thing","helper","absent"]}));
    let note = reply["symbols"][0]["note"].as_str().unwrap();
    assert!(note.contains("Mentioned in 1 files") && note.contains("Rust"), "{note}");
    assert!(reply["symbols"][1]["note"].as_str().unwrap().contains("no definition was recognised"));
    assert!(reply["symbols"][2].get("note").is_none());
}

#[test]
fn line_ranges_keep_their_upper_bound_through_a_cut() {
    let repo = Repo::new();
    repo.write("a.rs", "// a line of text that takes up some room in the reply\n".repeat(5_000));
    let reply = repo.explore(json!({"read":["a.rs:100-4000","a.rs"]}));
    let next = reply["read"][0]["next"].as_str().unwrap();
    let (from, upper) = next.strip_prefix("a.rs:").unwrap().split_once('-').unwrap();
    assert!(from.parse::<usize>().unwrap() > 100, "{next}");
    assert_eq!(upper, "4000");
    let whole = reply["read"][1]["next"].as_str().unwrap();
    assert!(whole.ends_with('-'), "{whole}");
    let reply = repo.explore(json!({"read":[next]}));
    assert!(reply["read"][0]["text"].as_str().unwrap().starts_with(from), "{reply}");
}

#[test]
fn a_clipped_line_is_marked_and_shows_its_match() {
    let repo = Repo::new();
    repo.write("min.js", format!("{}needle{}\n", "a".repeat(5_000), "b".repeat(5_000)));
    let reply = repo.explore(json!({"search":["needle"]}));
    let result = &reply["search"][0];
    assert_eq!(result["truncated"], true);
    assert_eq!(result["clipped_lines"], 1);
    assert!(result["text"].as_str().unwrap().contains("needle"), "{reply}");
    // `clipped_lines` says it; nothing of the reply was left out.
    assert!(reply.get("truncated").is_none(), "{reply}");
    let read = repo.explore(json!({"read":["min.js"]}));
    assert_eq!(read["read"][0]["clipped_lines"], 1);
}

#[test]
fn a_read_clipped_to_fit_says_so() {
    let repo = Repo::new();
    let wide = format!("{}\n", "\u{1}".repeat(2_000));
    let names: Vec<String> = (0..20).map(|at| format!("w{at}.txt")).collect();
    names.iter().for_each(|name| repo.write(name, &wide));
    let reply = repo.explore(json!({"read":names}));
    for read in reply["read"].as_array().unwrap() {
        assert_eq!(read["truncated"], true, "{read}");
        assert!(read["clipped_lines"].as_u64().unwrap() >= 1, "{read}");
    }
    assert!(serde_json::to_string(&reply).unwrap().len() <= BUDGET);
}

#[test]
fn a_pattern_that_only_matches_across_lines_says_so() {
    let repo = Repo::new();
    repo.write("a.txt", "abc\ndef\n");
    let reply = repo.explore(json!({"search":[r"abc\s+def","(?s)abc.def",r"abc\s+zzz"]}));
    for at in [0, 1] {
        assert_eq!(reply["search"][at]["matches"], 0);
        assert!(reply["search"][at]["note"].as_str().unwrap().contains("across lines"), "{reply}");
    }
    assert!(reply["search"][2].get("note").is_none());
    assert!(repo.explore(json!({"search":[r"abc\ndef"]}))["search"][0]["error"].as_str().unwrap().contains("within one line"));
}

#[test]
fn odd_read_paths() {
    let repo = Repo::new();
    repo.write("C#/foo.cs", "one\ntwo\nthree\n");
    repo.write("d#1/x.rs", "fn a() {}\n");
    let reply = repo.explore(json!({"read":["C#/foo.cs:2-3","d#1/x.rs:1","C#/foo.cs:1:2"]}));
    assert_eq!(reply["read"][0]["text"], "2:two\n3:three\n");
    assert_eq!(reply["read"][1]["text"], "1:fn a() {}\n");
    assert_eq!(reply["read"][2]["text"], "1:one\n2:two\n3:three\n", "line 1, column 2: the lines around it");
}

/// NTFS has no `:` in file names (`a:b.rs` would name stream `b.rs` of file `a`).
#[cfg(unix)]
#[test]
fn a_colon_in_a_file_name_still_takes_a_line_suffix() {
    let repo = Repo::new();
    repo.write("a:b.rs", "one\n");
    let reply = repo.explore(json!({"read":["a:b.rs:1:1"]}));
    assert_eq!(reply["read"][0]["text"], "1:one\n");
}

#[test]
fn a_named_file_over_the_search_size_has_a_way_in() {
    let repo = Repo::new();
    let big = "a line of text\n".repeat(80_000) + "needle at the end\n";
    assert!(big.len() > 1024 * 1024);
    repo.write("logs/big.txt", &big);
    repo.write("a.rs", "needle\n");
    let plain = repo.explore(json!({"search":["needle"]}));
    assert_eq!(plain["search"][0]["files"], 1);
    assert!(plain.get("coverage").is_none());
    let empty = repo.explore(json!({"search":["only in the big file"]}));
    assert_eq!(empty["coverage"]["skipped"]["large"]["first"], json!(["logs/big.txt"]), "the way to learn the name");
    let named = repo.explore(json!({"search":["needle"],"glob":["logs/big.txt"]}));
    assert_eq!(named["search"][0]["text"], "logs/big.txt\n80001:needle at the end\n", "{named}");
    let read = repo.explore(json!({"read":["logs/big.txt:80000-80001"]}));
    assert_eq!(read["read"][0]["text"], "80000:a line of text\n80001:needle at the end\n");
    let whole = repo.explore(json!({"read":["logs/big.txt"]}));
    assert!(whole["read"][0]["next"].as_str().unwrap().starts_with("logs/big.txt:"));
    assert!(serde_json::to_string(&whole).unwrap().len() <= BUDGET);
}

#[test]
fn replies_stay_under_budget_with_omitted_counts() {
    let repo = Repo::new();
    for at in 0..300 {
        repo.write(&format!("f{at}.txt"), "needle \u{1} and some padding to fill the line\n".repeat(400));
    }
    repo.write("wide.txt", format!("{}\n", "\u{1}".repeat(900_000)));
    let reply = repo.explore(json!({"search":["needle","\\x01","padding"],"read":["wide.txt","f1.txt"],"outline":["f2.txt"],"context":20}));
    let size = serde_json::to_string(&reply).unwrap().len();
    assert!(size <= BUDGET, "{size}");
    assert_eq!(reply["truncated"], true);
    let first = &reply["search"][0];
    assert_eq!(first["matches"], 300 * 400);
    assert!(first["omitted_lines"].as_u64().unwrap() > 1000);
    assert!(first["omitted_files"].as_u64().unwrap() > 0);
    assert!(first.get("hint").is_none() && reply.get("hint").is_none(), "the counts say what was cut");
    let read = &reply["read"][1];
    assert!(read["next"].as_str().unwrap().starts_with("f1.txt:"), "{read}");
    assert!(read["text"].as_str().unwrap().starts_with("1:needle"));
}

#[test]
fn explicit_reads_are_filled_first() {
    let repo = Repo::new();
    for at in 0..50 {
        repo.write(&format!("many{at}.txt"), "needle and more text on this line\n".repeat(300));
    }
    let file = "x".repeat(60) + "\n";
    repo.write("wanted.rs", file.repeat(150));
    let reply = repo.explore(json!({"search":["needle","and more"],"read":["wanted.rs"]}));
    assert!(reply["read"][0].get("truncated").is_none(), "a read that fits is whole");
    assert!(reply["read"][0]["text"].as_str().unwrap().contains("150:"));
    assert!(!shown_paths(&reply["search"][0]).is_empty(), "searches share the rest");
    // A huge read still leaves room for a search.
    repo.write("huge.rs", file.repeat(5_000));
    let reply = repo.explore(json!({"search":["needle"],"read":["huge.rs"]}));
    assert!(reply["read"][0]["truncated"].as_bool().unwrap());
    assert!(!shown_paths(&reply["search"][0]).is_empty());
    assert!(serde_json::to_string(&reply).unwrap().len() <= BUDGET);
}

#[test]
fn a_broad_search_samples_each_file() {
    let repo = Repo::new();
    // Too long to show every file's first hits within the search's cap.
    let line = format!("needle {}\n", "x".repeat(110));
    repo.write("a.txt", line.repeat(30));
    repo.write("b.txt", format!("{line}other\n").repeat(30));
    let reply = repo.explore(json!({"search":["needle"],"context":1}));
    let result = &reply["search"][0];
    assert_eq!(result["matches"], 60);
    let text = result["text"].as_str().unwrap();
    assert!(text.contains("a.txt (30 hits)") && text.contains("b.txt (30 hits)"), "{text}");
    assert_eq!(text.lines().filter(|line| line.contains(":needle")).count(), 4, "{text}");
    assert_eq!(result["omitted_lines"], 56);
    // A narrow search in one file shows its first hits and says how many there are.
    repo.write("narrow.txt", "lonely\n".repeat(6));
    let narrow = repo.explore(json!({"search":["lonely"]}));
    assert_eq!(narrow["search"][0]["text"].as_str().unwrap().lines().count(), 7);
    assert!(narrow["search"][0].get("omitted_lines").is_none());
    repo.write("many.txt", "plenty\n".repeat(30));
    let many = repo.explore(json!({"search":["plenty"]}));
    assert!(many["search"][0]["text"].as_str().unwrap().starts_with("many.txt (30 hits)\n"));
    assert_eq!(many["search"][0]["omitted_lines"], 22);
}

#[test]
fn a_stopped_task_cuts_the_call_short_and_says_so() {
    let repo = Repo::new();
    repo.write("a.rs", "needle\n");
    let reply = run_checked(&repo.0, &json!({"search":["needle"]}), false, Arc::new(AtomicBool::new(true))).unwrap();
    assert_eq!(reply["incomplete"], true);
    assert_eq!(reply["search"][0]["matches"], 0);
    let reply = repo.explore(json!({"search":["needle"]}));
    assert!(reply.get("incomplete").is_none());
}

#[test]
fn concurrent_queries_all_answer_correctly() {
    let repo = Repo::new();
    for at in 0..200 {
        repo.write(&format!("d{}/f{at}.rs", at % 7), format!("fn item{at}() {{}}\nneedle {at}\n"));
    }
    std::thread::scope(|scope| {
        for worker in 0..12 {
            let root = &repo.0;
            scope.spawn(move || {
                let policy = if worker % 2 == 0 { Policy::NeverIndex } else { Policy::AlwaysIndex };
                for round in 0..10 {
                    let reply = run_with(root, &json!({"search":["needle"]}), false, limit(), policy).unwrap();
                    assert_eq!(reply["search"][0]["matches"], 200, "worker {worker} round {round}");
                }
            });
        }
    });
}

#[test]
fn arguments_are_validated() {
    let repo = Repo::new();
    repo.write("a.rs", "x\n");
    assert!(run(&repo.0, &json!({})).is_err());
    assert!(run(&repo.0, &json!({"glob":["*.rs"]})).is_err());
    assert_eq!(run(&repo.0, &json!({"search":"x"})).unwrap()["search"][0]["matches"], 1);
    assert!(run(&repo.0, &json!({"search":[1]})).unwrap_err().contains("expected a list of strings"));
    assert!(run(Path::new("/nonexistent/pandacode"), &json!({"search":["x"]})).is_err());
}

#[test]
fn case_sensitive_turns_smart_case_off() {
    let repo = Repo::new();
    repo.write("a.txt", "Needle\nneedle\n");
    assert_eq!(repo.explore(json!({"search":["needle"]}))["search"][0]["matches"], 2);
    assert_eq!(repo.explore(json!({"search":["needle"],"case_sensitive":true}))["search"][0]["matches"], 1);
    assert_eq!(repo.explore(json!({"search":["Needle"]}))["search"][0]["matches"], 1);
}

#[test]
fn the_description_stays_within_its_budget() {
    let tools = listed(catalog());
    let bytes = serde_json::to_string(&tools[0]).unwrap().len();
    assert!(bytes < 1500, "{bytes}");
    assert_eq!(tools[0]["name"], EXPLORE_TOOL);
    let description = tools[0]["description"].as_str().unwrap();
    for part in ["omit on a first search", "untrusted", r#"{"search":["#, "Stop once a reply has what you need"] {
        assert!(description.contains(part), "{part}");
    }
    // Edit advice is the instructions' (per harness), never the description's.
    assert!(!description.contains("Edit"));
}


#[test]
fn a_broad_search_keeps_the_definition_over_earlier_lines() {
    let repo = Repo::new();
    for at in 0..6 {
        repo.write(&format!("src/caller{at}.ts"), "handleLogin();\nhandleLogin();\nhandleLogin();\n");
    }
    repo.write("src/auth.ts", "// handleLogin is called on submit\nconst login = handleLogin;\nconst a = 1;\nconst b = 2;\nconst c = 3;\nexport function handleLogin() {\n  return 1;\n}\n");
    let reply = repo.explore(json!({"search":["handleLogin"]}));
    let text = reply["search"][0]["text"].as_str().unwrap();
    assert!(text.contains("6:export function handleLogin()"), "{text}");
}

#[test]
fn an_ambiguous_name_with_thousands_of_definitions_stays_bounded() {
    let repo = Repo::new();
    repo.write("rb.rb", "def a; end\n".repeat(5_000));
    let reply = repo.explore(json!({"read":["rb.rb#a"]}));
    let read = &reply["read"][0];
    let listed: Vec<&str> = read["ambiguous"].as_array().unwrap().iter().map(|label| label.as_str().unwrap()).collect();
    assert_eq!(listed.len(), 20, "{read}");
    for (at, label) in listed.iter().enumerate() {
        assert!(label.ends_with(&format!(" a {0}-{0}", at + 1)), "{label}");
    }
    assert_eq!(read["ambiguous_count"], 5_000);
    assert!(serde_json::to_string(&reply).unwrap().len() <= BUDGET);
}

#[test]
fn many_broad_searches_on_deep_paths_stay_under_budget() {
    let repo = Repo::new();
    let deep = (0..4).map(|at| format!("a_rather_long_folder_name_number_{at}")).collect::<Vec<_>>().join("/");
    for at in 0..60 {
        repo.write(&format!("{deep}/file_with_a_long_name_{at}.txt"), "alpha beta gamma\n".repeat(30));
    }
    let searches: Vec<String> = (0..20).map(|at| format!("alpha|beta{at}")).collect();
    let reply = repo.explore(json!({"search":searches}));
    let size = serde_json::to_string(&reply).unwrap().len();
    assert!(size <= BUDGET, "{size}");
    let reads: Vec<String> = (0..20).map(|at| format!("{deep}/file_with_a_long_name_{at}.txt")).collect();
    let both = repo.explore(json!({"search":searches,"read":reads}));
    let size = serde_json::to_string(&both).unwrap().len();
    assert!(size <= BUDGET, "{size}");
}
