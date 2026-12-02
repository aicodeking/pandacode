use super::*;

#[test]
fn enclosing_is_the_innermost_definition_in_one_pass() {
    let found = symbols("a.rs", "impl A {\n    fn b() {\n        c();\n    }\n}\nfn d() {}\nlet x;\n");
    let mut enclosing = Enclosing::new(&found);
    assert_eq!(enclosing.at(1).unwrap().name, "A");
    assert_eq!(enclosing.at(3).unwrap().name, "b");
    assert_eq!(enclosing.at(5).unwrap().name, "A");
    assert_eq!(enclosing.at(6).unwrap().name, "d");
    assert!(enclosing.at(7).is_none());
    assert!(symbols("notes.txt", "fn a() {}").is_empty());
}

#[test]
fn qualifiers_match_a_whole_word_of_the_container() {
    let found = symbols("a.rs", "impl Display for Foo<'a> {\n    fn run() {}\n}\nimpl Food {\n    fn run() {}\n}\n");
    let run = found.iter().filter(|s| s.name == "run").collect::<Vec<_>>();
    assert!(qualified_by(&found, run[0], "Foo") && qualified_by(&found, run[0], "Display"));
    assert!(!qualified_by(&found, run[1], "Foo") && qualified_by(&found, run[1], "Food"));
}

/// Each of these took minutes while every definition scanned ahead to the end of the file.
#[test]
fn hostile_files_stay_linear() {
    let cases = [
        ("unclosed.rs", "fn a() {\n".repeat(100_000)),
        ("unclosed.ts", "function a() {\n".repeat(70_000)),
        ("noend.rb", "def a\n".repeat(150_000)),
        ("flat.py", "def a():\n".repeat(100_000)),
        ("one_line.rs", format!("fn a() {{ {} }}\n", "{}".repeat(450_000))),
        ("signatures.rs", "fn a(\n".repeat(150_000)),
        ("closed.rs", "fn a() {}\n".repeat(100_000)),
    ];
    for (path, text) in cases {
        let started = Instant::now();
        let found = symbols(path, &text);
        let line = found.len() / 2;
        let mut enclosing = Enclosing::new(&found);
        (1..=line).for_each(|line| {
            enclosing.at(line);
        });
        assert!(started.elapsed() < Duration::from_secs(60), "{path}: {:?}", started.elapsed());
    }
}

#[test]
fn an_expired_limit_ends_extraction() {
    let done = Limit::lasting(Duration::ZERO, Arc::default());
    assert!(extract("a.rs", &"fn a() {}\n".repeat(10), &done).is_empty());
    assert!(done.was_cut());
}

#[test]
fn deeply_nested_multi_brace_spans_are_exact_and_bounded() {
    let count = 8_000;
    let mut text = (0..count).map(|index| format!("fn f{index}() {{ {{\n")).collect::<String>();
    text.push_str(&"}\n}\n".repeat(count));
    let budget = Limit::lasting(Duration::from_secs(10), Arc::default());
    let started = Instant::now();
    let found = extract("nested.rs", &text, &budget);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!budget.was_cut(), "nested brace resolution exhausted its budget");
    assert_eq!(found.len(), count);
    for (index, symbol) in found.iter().enumerate() {
        assert_eq!((symbol.name.as_str(), symbol.line, symbol.end), (format!("f{index}").as_str(), index + 1, 3 * count - 2 * index));
    }
    let stopped = Limit::new(Arc::new(AtomicBool::new(true)));
    let started = Instant::now();
    assert!(extract("nested.rs", &text, &stopped).is_empty());
    assert!(stopped.was_cut());
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn deeply_nested_python_spans_keep_literal_and_bracket_lines() {
    // Stay below the definition rule's 2,000-byte line cap, even at the deepest indent.
    let count = 1_800;
    let mut text = (0..count).map(|index| format!("{}def f{index}():\n", " ".repeat(index))).collect::<String>();
    text.push_str(&format!("{}value = [\n", " ".repeat(count)));
    text.push_str(&"0,\n".repeat(8_000));
    text.push_str("]\n\n# low comment\n");
    text.push_str(&format!("{}doc = \"\"\"\n", " ".repeat(count)));
    text.push_str("\n# literal comment\ndef fake():\n\"\"\"\n\n# trailing comment\n");
    let end = text.lines().count() - 2;
    let budget = Limit::lasting(Duration::from_secs(10), Arc::default());
    let started = Instant::now();
    let found = extract("nested.py", &text, &budget);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!budget.was_cut(), "nested indentation resolution exhausted its budget");
    assert_eq!(found.len(), count);
    for (index, symbol) in found.iter().enumerate() {
        assert_eq!((symbol.line, symbol.end), (index + 1, end));
    }
    let stopped = Limit::new(Arc::new(AtomicBool::new(true)));
    let started = Instant::now();
    assert!(extract("nested.py", &text, &stopped).is_empty());
    assert!(stopped.was_cut());
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn block_openings_declarations_and_reordered_signatures_keep_spans() {
    let found = names("spans.rs", "fn outer(\nfn inner() {\n) {\n}\n}\nfn declared();\nfn double() { {\n}\n}\nmod unclosed {\n");
    has(&found, "outer", "fn", 1, 5);
    has(&found, "inner", "fn", 2, 5);
    has(&found, "declared", "fn", 6, 6);
    has(&found, "double", "fn", 7, 9);
    has(&found, "unclosed", "mod", 10, 10);
    // A malformed signature can find its opening after a later definition's opening.
    let found = names("reordered.rs", "mod container {\nfn outer(\n} ->\nfn inner() {\n{\n}\n}\n");
    has(&found, "container", "mod", 1, 3);
    has(&found, "outer", "fn", 2, 6);
    has(&found, "inner", "fn", 4, 7);
}

#[test]
fn lexing_checks_stop_and_deadline_before_recording_lines() {
    let lines = vec!["fn f() { {"; 8_000];
    for done in [Limit::new(Arc::new(AtomicBool::new(true))), Limit::lasting(Duration::ZERO, Arc::default())] {
        let lex = Lexed::new(&lines, Language::Rust, &done);
        assert!(lex.inside_literal.is_empty());
        assert!(done.was_cut());
    }
}

#[test]
fn python_spans_match_the_line_scan_at_mixed_bracket_and_indent_depths() {
    // Include incomplete expressions and strings: the outline is intentionally tolerant of
    // malformed code, so a stack that assumes valid nesting would change existing spans.
    let fragments = ["def f():", "class C:", "value = [", "]", "return (", ")", "pass", "", "# comment", "\"\"\"", "literal text"];
    let mut state = 37u64;
    for _ in 0..100 {
        let mut text = String::new();
        for _ in 0..100 {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let fragment = fragments[(state >> 32) as usize % fragments.len()];
            let indent = (state >> 16) as usize % 8;
            text.push_str(&format!("{}{fragment}\n", " ".repeat(indent)));
        }
        let lines = text.lines().collect::<Vec<_>>();
        let lex = Lexed::new(&lines, Language::Python, &limit());
        for symbol in symbols("mixed.py", &text) {
            let start = symbol.line - 1;
            let mut end = start;
            for index in start..lines.len() {
                let trimmed = lines[index].trim();
                if index > start && lex.inside_literal[index] {
                    end = index;
                } else if trimmed.is_empty() || (index > start && trimmed.starts_with('#')) {
                    continue;
                } else if index > start && lex.parens_before[index] <= lex.parens_before[start] && indent_of(lines[index]) <= indent_of(lines[start]) {
                    break;
                } else {
                    end = index;
                }
            }
            assert_eq!(symbol.end, end + 1, "{symbol:?} in {text}");
        }
    }
}

#[test]
fn jsx_text_with_an_apostrophe_or_a_url_keeps_blocks_apart() {
    let text = "export function A() {\n  return (\n    <div>\n      {open && <span>Can't save</span>}\n      {show && <p>see https://x</p>}\n    </div>\n  );\n}\nfunction B() {\n  return 1;\n}\nfunction C() {\n  return 2;\n}\n";
    let found = names("a.tsx", text);
    has(&found, "A", "function", 1, 8);
    has(&found, "B", "function", 9, 11);
    has(&found, "C", "function", 12, 14);
}

/// JSX text with a quote and an expression, and a `default:` label right
/// before a comment, each once shifted every later block end.
#[test]
fn jsx_apostrophes_and_a_label_before_a_comment_keep_block_ends() {
    let found = names("a.tsx", "function A() {\n  return <p>It's {x ? 'a' : 'b'}</p>;\n}\nfunction B() {\n}\n");
    has(&found, "A", "function", 1, 3);
    has(&found, "B", "function", 4, 5);
    let found = names("d.js", "function D(x) {\n  switch (x) {\n    default:// fall through {\n  }\n  return 1;\n}\nfunction E() {\n  return 2;\n}\n");
    has(&found, "D", "function", 1, 6);
    has(&found, "E", "function", 7, 9);
    let found = names("u.tsx", "function U() {\n  return <a>https://example.com</a>;\n}\n");
    has(&found, "U", "function", 1, 3);
}

#[test]
fn inline_object_defaults_and_types_keep_the_whole_script_signature() {
    for (text, end) in [
        ("export const loadUser = (options = {}) =>\n  validate(options);\n", 2),
        ("export function loadUser(input: {id: string}):\nUser {\n  return validate(input);\n}\n", 4),
        ("export const loadUser = (\n  options = {},\n) =>\n  validate(\n    options\n  );\n", 6),
    ] {
        let found = names("user.ts", text);
        has(&found, "loadUser", "function", 1, end);
    }
    let found = names("one.rs", "fn a() {}\npub struct Foo<'a> { x: &'a str }\nimpl Foo for Bar { fn x(&self) {} }\n");
    for (index, symbol) in found.iter().enumerate() {
        assert_eq!((symbol.2, symbol.3), (index + 1, index + 1));
    }
}

#[test]
fn failed_regex_and_stray_quote_scans_stay_linear() {
    for text in ["/[".repeat(40_000), "a'".repeat(40_000), "a` ".repeat(27_000), "a' ".repeat(20_000) + &" ".repeat(20_000)] {
        let lines = [text.as_str()];
        let started = Instant::now();
        let lex = Lexed::new(&lines, Language::Script, &limit());
        assert_eq!(lex.inside_literal.len(), 1);
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        for done in [Limit::new(Arc::new(AtomicBool::new(true))), Limit::lasting(Duration::ZERO, Arc::default())] {
            let started = Instant::now();
            assert!(Lexed::new(&lines, Language::Script, &done).inside_literal.is_empty());
            assert!(started.elapsed() < Duration::from_secs(2));
            assert!(done.was_cut());
        }
    }
}

#[test]
fn a_single_long_line_can_expire_during_lexing() {
    for prefix in ["", "\"", "/*", "a` "] {
        let text = format!("{prefix}{}", "x".repeat(16 * 1024 * 1024));
        let done = Limit::lasting(Duration::from_millis(2), Arc::default());
        let started = Instant::now();
        let lex = Lexed::new(&[text.as_str()], Language::Script, &done);
        assert!(lex.inside_literal.is_empty(), "{prefix:?}: the interrupted line must not be recorded");
        assert!(done.was_cut());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn parse_metadata_is_bounded_and_released_after_each_extraction() {
    let text = "\n".repeat(1_048_576);
    let budget = limit();
    assert!(extract("blank.js", &text, &budget).is_empty());
    assert!(budget.was_cut());
    // The refused parse took no scratch bytes, and reservations return their full allowance.
    assert!(budget.reserve_parse_bytes(super::super::limit::MAX_PARSE_BYTES).is_some());
    let budget = Limit::with_parse_bytes(LINE_METADATA_BYTES);
    for _ in 0..3 {
        let found = extract("a.rs", "fn a() {}\n", &budget);
        assert_eq!(found.len(), 1);
        assert!(!budget.was_cut());
    }
    let held = budget.reserve_parse_bytes(1).unwrap();
    assert!(extract("a.rs", "fn a() {}\n", &budget).is_empty());
    assert!(budget.was_cut());
    drop(held);
    assert_eq!(extract("a.rs", "fn a() {}\n", &budget).len(), 1);
}

#[test]
fn qualified_lookup_is_linear_and_honors_stopped_limits() {
    let symbols: Vec<_> = (1..=80_000).map(|line| Symbol { name: "run".into(), qualifier: None, kind: "fn", line, end: line }).collect();
    let budget = limit();
    let mut count = 0;
    let started = Instant::now();
    qualified_matches(&symbols, Some("Missing"), |symbol| symbol.name == "run", &budget, |_| count += 1);
    assert_eq!(count, 0);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    for qualifier in [None, Some("Missing")] {
        let done = Limit::new(Arc::new(AtomicBool::new(true)));
        qualified_matches(&symbols, qualifier, |_| panic!("a stopped lookup must not test candidates"), &done, |_| panic!("a stopped lookup must not yield candidates"));
        assert!(done.was_cut());
    }
}

#[test]
fn linear_qualifiers_match_the_reference_including_same_line_duplicates() {
    let mut state = 37u64;
    for _ in 0..100 {
        let mut symbols = Vec::new();
        for line in 1..=12 {
            for _ in 0..5 {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let name = ["Foo", "Bar", "impl Foo for Bar", "Food", "run"][(state >> 32) as usize % 5];
                let end = line + (state as usize % 4);
                let symbol = Symbol { name: name.into(), qualifier: None, kind: "fn", line, end };
                symbols.push(symbol.clone());
                if state.is_multiple_of(3) {
                    symbols.push(symbol);
                }
            }
        }
        for qualifier in [None, Some("Foo"), Some("Bar"), Some("run"), Some("Missing")] {
            let expected: Vec<_> = symbols.iter().filter(|symbol| qualifier.is_none_or(|q| qualified_by(&symbols, symbol, q))).collect();
            let mut actual = Vec::new();
            qualified_matches(&symbols, qualifier, |_| true, &limit(), |symbol| actual.push(symbol));
            assert_eq!(actual, expected, "{qualifier:?}");
        }
    }
}

#[test]
fn non_nested_receiver_methods_keep_their_qualifiers() {
    for (path, text, qualifier, name) in [
        ("a.go", "func (s *Server) Run() {}\n", "Server", "Run"),
        ("a.go", "func (Server) Run() {}\n", "Server", "Run"),
        ("a.cpp", "void A::method() {}\n", "A", "method"),
        ("a.cpp", "std::string A::method() {}\n", "A", "method"),
        ("a.cpp", "const Foo *A::method() {}\n", "A", "method"),
        ("a.cpp", "void Foo::Bar::baz() {}\n", "Bar", "baz"),
        ("a.cpp", "Foo::Bar::Bar() {}\n", "Bar", "Bar"),
        ("a.kt", "fun Foo.bar() {}\n", "Foo", "bar"),
        ("a.rb", "def Foo.bar\nend\n", "Foo", "bar"),
    ] {
        let found = symbols(path, text);
        let symbol = found.iter().find(|symbol| symbol.name == name).unwrap();
        assert!(qualified_by(&found, symbol, qualifier), "{path}: {found:?}");
        let mut matched = Vec::new();
        qualified_matches(&found, Some(qualifier), |symbol| symbol.name == name, &limit(), |symbol| matched.push(symbol));
        assert_eq!(matched, [symbol]);
        let mut wrong = Vec::new();
        qualified_matches(&found, Some(&format!("{qualifier}Extra")), |_| true, &limit(), |symbol| wrong.push(symbol));
        assert!(wrong.is_empty());
    }
}
