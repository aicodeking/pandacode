use super::*;

#[test]
fn cpp_qualified_calls_are_not_definitions() {
    for text in [
        "    std::for_each(v.begin(), v.end(), [](int x) {\n",
        "    QObject::connect(btn, &QPushButton::clicked, this, [this] {\n",
        "    spdlog::info(\"x {}\",\n",
        "Foo::Bar::baz() {}\n",
        "inline A::method() {}\n",
        "constexpr A::method() {}\n",
        "namespace foo {\n    {\n        A::A()\n    }\n}\n",
        "class C {\n    void f() {\n        A::A()\n    }\n};\n",
        "void f() {\n    A::A()\n}\n",
        "void f() {\nA::A()\n}\n",
        "void f() {\n    void A::method() {\n    }\n}\n",
        "void f() {\n    std::for_each(v.begin(), v.end(), [](int x) {\n    });\n    QObject::connect(btn, &QPushButton::clicked, this, [this] {\n    });\n    spdlog::info(\"x {}\",\n        1);\n    A::A();\n}\n",
    ] {
        let found = symbols("a.cpp", text);
        assert!(found.iter().all(|symbol| symbol.qualifier.is_none()), "{text}: {found:?}");
        assert!(found.iter().all(|symbol| !["for_each", "connect", "info", "baz", "A", "method"].contains(&symbol.name.as_str())), "{text}: {found:?}");
    }
}

#[test]
fn cpp_qualified_definitions_accept_types_and_constructors_in_namespaces() {
    for (declaration, qualifier, name) in [
        ("void A::method() {}", "A", "method"),
        ("std::string ns::A::method() {}", "ns::A", "method"),
        ("Foo* A::make() {}", "A", "make"),
        ("Foo&A::get() {}", "A", "get"),
        ("A::A() {}", "A", "A"),
        ("A::~A() {}", "A", "A"),
        ("inline A::A() {}", "A", "A"),
        ("inline void A::method() {}", "A", "method"),
    ] {
        for text in [format!("{declaration}\n"), format!("namespace foo {{\n    {declaration}\n}}\n"), format!("namespace foo\n{{\n    {declaration}\n}}\n")] {
            let found = symbols("a.cpp", &text);
            assert!(found.iter().any(|symbol| symbol.name == name && symbol.qualifier.as_deref() == Some(qualifier)), "{text}: {found:?}");
        }
    }
}

#[test]
fn cpp_namespace_and_linkage_blocks_keep_qualified_definitions_and_reject_calls() {
    for header in [
        "namespace {", "namespace /* anon */ {", "namespace { // internal",
        "namespace\n{", "namespace /* anon */\n{",
        "inline namespace v1 {", "inline namespace v1::v2 {",
        "namespace a::b {", "namespace a::inline b {",
        "namespace foo { // helpers", "namespace foo { /* helpers */",
        "namespace foo // helpers\n{", "namespace foo /* helpers */\n{",
        "namespace outer {\nnamespace {", "namespace outer {\ninline namespace inner {",
        "extern \"C\" {", "extern \"C\"\n{", "extern \"C++\" { // linkage",
    ] {
        let closes = "}\n".repeat(header.matches('{').count());
        let text = format!("{header}\nvoid Foo::bar() {{\n    std::for_each(v.begin(), v.end(), [](int x) {{\n    }});\n    QObject::connect(btn, signal, this, [this] {{\n    }});\n    spdlog::info(\"value\",\n        1);\n    Widget::helper();\n    Widget::Widget()\n    void Widget::bogus() {{}}\n}}\nFoo::Foo() {{}}\n{closes}void After::done() {{}}\n");
        let found = symbols("a.cpp", &text);
        for (qualifier, name) in [("Foo", "bar"), ("Foo", "Foo"), ("After", "done")] {
            assert!(found.iter().any(|symbol| symbol.name == name && symbol.qualifier.as_deref() == Some(qualifier)), "{header}: {found:?}");
        }
        assert!(found.iter().all(|symbol| !symbol.name.is_empty()), "{header}: {found:?}");
        assert!(found.iter().all(|symbol| !["for_each", "connect", "info", "helper", "Widget", "bogus"].contains(&symbol.name.as_str())), "{header}: {found:?}");
    }
}

#[test]
fn cpp_commented_named_containers_keep_clean_names_and_spans() {
    for (header, qualifier, name) in [
        ("inline namespace v1 { // version", None, "v1"),
        ("namespace a::b { /* nested */", Some("a"), "b"),
        ("namespace a::inline b {", Some("a"), "b"),
        ("namespace a::b::c {", Some("a::b"), "c"),
        ("inline namespace v1::v2 {", Some("v1"), "v2"),
        ("namespace foo // helpers\n{", None, "foo"),
        ("class Foo { // implementation", None, "Foo"),
        ("struct Foo { /* implementation */", None, "Foo"),
        ("union Foo // implementation\n{", None, "Foo"),
        ("enum class Foo { // implementation", None, "Foo"),
    ] {
        let text = format!("{header}\n    void Widget::method() {{}}\n}};\n");
        let found = symbols("a.cpp", &text);
        let container = found.iter().find(|symbol| symbol.name == name && symbol.kind == "class").unwrap_or_else(|| panic!("{header}: {found:?}"));
        assert_eq!(container.qualifier.as_deref(), qualifier, "{header}: {found:?}");
        assert_eq!((container.line, container.end), (1, text.lines().count()), "{header}: {found:?}");
        assert!(found.iter().any(|symbol| symbol.name == "method" && symbol.qualifier.as_deref() == Some("Widget")), "{header}: {found:?}");
    }
}

#[test]
fn nested_cpp_namespaces_are_found_by_their_qualified_names() {
    let text = "namespace a::b {\nvoid run() {}\n}\nnamespace a::inline b::c {\nint go() { return 1; }\n}\nnamespace x {\nvoid run() {}\n}\n";
    let found = symbols("a.cpp", text);
    let b = found.iter().find(|symbol| symbol.name == "b").unwrap();
    let c = found.iter().find(|symbol| symbol.name == "c").unwrap();
    assert_eq!((b.qualifier.as_deref(), b.line, b.end), (Some("a"), 1, 3), "{found:?}");
    assert_eq!((c.qualifier.as_deref(), c.line, c.end), (Some("a::b"), 4, 6), "{found:?}");
    assert_eq!(lookup(&found, Some("a"), "b"), [b]);
    assert_eq!(lookup(&found, None, "b"), [b]);
    assert_eq!(lookup(&found, Some("b"), "c"), [c]);
    assert!(lookup(&found, Some("x"), "b").is_empty());
    // What a nested namespace holds is qualified by its own name, never its enclosing path.
    let run = found.iter().find(|symbol| symbol.name == "run" && symbol.line == 2).unwrap();
    assert_eq!(lookup(&found, Some("b"), "run"), [run]);
    assert!(lookup(&found, Some("a"), "run").is_empty());
    assert_eq!(lookup(&found, Some("x"), "run").len(), 1);
    assert_eq!(lookup(&found, Some("c"), "go").len(), 1);
    assert!(lookup(&found, Some("a"), "go").is_empty());
    assert!(lookup(&found, Some("b"), "go").is_empty());
}

#[test]
fn cpp_one_line_definitions_are_extracted_with_their_qualifiers() {
    for (text, qualifier, name, line) in [
        ("class Vec {\n public:\n    int size() const { return n_; }\n};\n", None, "size", 3),
        ("inline int Vec::cap() const { return c_; }\n", Some("Vec"), "cap", 1),
        ("Foo::Foo() : x_(0) { init(); }\n", Some("Foo"), "Foo", 1),
        ("struct S {\n    static int zero() { return 0; };\n};\n", None, "zero", 2),
        ("static int zero() { return 0; };\n", None, "zero", 1),
        ("int add(int a, int b) { return a + b; }\n", None, "add", 1),
        ("namespace ns {\ninline int Vec::cap() const { return c_; }\nFoo::Foo() : x_(0) { init(); }\n}\n", Some("Vec"), "cap", 2),
        ("namespace ns {\ninline int Vec::cap() const { return c_; }\nFoo::Foo() : x_(0) { init(); }\n}\n", Some("Foo"), "Foo", 3),
        ("namespace ns {\nclass Vec {\n    int size() const { return n_; }\n    void put(int v) { data_.push_back(v); }\n};\n}\n", None, "put", 4),
    ] {
        let found = symbols("a.cpp", text);
        let symbol = found.iter().find(|symbol| symbol.name == name && symbol.line == line).unwrap_or_else(|| panic!("{text}: {found:?}"));
        assert_eq!((symbol.qualifier.as_deref(), symbol.end), (qualifier, line), "{text}: {found:?}");
        assert_eq!(lookup(&found, qualifier, name), [symbol], "{text}");
    }
    // Definitions after a one-liner still resolve, so its span ends on its own line.
    let found = symbols("a.cpp", "int a() { return 1; }\nvoid Foo::b() {\n    x();\n}\n");
    assert!(found.iter().any(|symbol| symbol.name == "b" && symbol.qualifier.as_deref() == Some("Foo") && (symbol.line, symbol.end) == (2, 4)), "{found:?}");
}

#[test]
fn cpp_declarations_and_one_line_calls_stay_out() {
    for text in [
        "int size() const;\n", "void foo(int a);\n", "int Vec::cap() const;\n",
        "class Vec {\n    int size() const;\n    void foo(int a);\n};\n",
        "void f() {\n    std::for_each(v.begin(), v.end(), [](int x) { use(x); });\n    QObject::connect(b, s, this, [this] { run(); });\n    Widget::helper();\n    std::vector<int>::push_back(x);\n    Box<int>::helper();\n    if (x) { return y; }\n    while (go) { step(); }\n}\n",
        "void f() {\n    Box<int>::Box() { init(); }\n    void Box<T>::put(T v) { use(v); }\n}\n",
    ] {
        let found = symbols("a.cpp", text);
        let unexpected = ["size", "foo", "cap", "for_each", "connect", "helper", "push_back", "Box", "put", "if", "while"];
        assert!(found.iter().all(|symbol| !unexpected.contains(&symbol.name.as_str())), "{text}: {found:?}");
    }
}

#[test]
fn cpp_template_out_of_line_definitions_keep_their_class_qualifier() {
    for (text, qualifier, name) in [
        ("template <typename T>\nvoid Box<T>::put(T v) {\n    items.push_back(v);\n}\n", "Box", "put"),
        ("template <typename K, typename V>\ninline int Map<K, V>::size() const { return n_; }\n", "Map", "size"),
        ("template <typename T>\nBox<T>::Box() {}\n", "Box", "Box"),
        ("template <typename T>\nBox<T>::~Box() {}\n", "Box", "Box"),
        ("template <typename T> template <typename U>\nvoid Outer<T>::Inner<U>::run() {\n}\n", "Outer::Inner", "run"),
        ("namespace ns {\ntemplate <typename T>\nvoid Box<T>::put(T v) {\n}\n}\n", "Box", "put"),
    ] {
        let found = symbols("a.cpp", text);
        let symbol = found.iter().find(|symbol| symbol.name == name).unwrap_or_else(|| panic!("{text}: {found:?}"));
        assert_eq!((symbol.kind, symbol.qualifier.as_deref()), ("function", Some(qualifier)), "{text}: {found:?}");
        let last = qualifier.rsplit("::").next();
        assert_eq!(lookup(&found, last, name), [symbol], "{text}");
    }
}

#[test]
fn java_one_line_methods_are_extracted_and_declarations_are_not() {
    let text = "class Account {\n    public int getBalance() { return balance; }\n    private static String id() { return \"x\"; }\n    public void reset() { count = 0; }\n    void run() {\n        if (x) { return y; }\n        while (go) { step(); }\n        synchronized (lock) { n++; }\n    }\n}\ninterface Shape {\n    int getBalance();\n    abstract void reset();\n}\n";
    let found = names("A.java", text);
    for (name, line) in [("getBalance", 2), ("id", 3), ("reset", 4)] {
        has(&found, name, "method", line, line);
    }
    has(&found, "run", "method", 5, 9);
    assert_eq!(found.iter().filter(|s| s.0 == "getBalance" || s.0 == "reset").count(), 2, "{found:?}");
    assert!(found.iter().all(|s| !["if", "while", "synchronized"].contains(&s.0.as_str())), "{found:?}");
}

#[test]
fn script_one_line_class_methods_are_extracted_and_signatures_are_not() {
    let text = "class Cart {\n  count(): number { return this.items.length; }\n  get total(): number { return this.sum; }\n  set value(v: number) { this.v = v; }\n  private reset() { this.n = 0; }\n  async ping(): Promise<void> { await noop(); }\n  run() {\n    if (ok) { return 1; }\n    for (const x of xs) { f(x); }\n    try { g(); } catch (e) { log(e); }\n    switch (k) { default: break; }\n    items.forEach((x) => { total += x; });\n  }\n}\ninterface Counter {\n  count(): number;\n  shape(): { n: number };\n}\nabstract class Base {\n  abstract reset(): void;\n  count(): number;\n  count(n?: number): number { return n ?? 0; }\n}\n";
    let found = names("a.ts", text);
    for (name, line) in [("count", 2), ("total", 3), ("value", 4), ("reset", 5), ("ping", 6), ("count", 22)] {
        has(&found, name, "method", line, line);
    }
    has(&found, "run", "method", 7, 13);
    assert_eq!(found.iter().filter(|s| ["count", "reset", "shape"].contains(&s.0.as_str())).count(), 3, "{found:?}");
    assert!(found.iter().all(|s| !["if", "for", "catch", "switch", "forEach"].contains(&s.0.as_str())), "{found:?}");
}

#[test]
fn script_declarations_ending_in_object_types_are_not_one_line_bodies() {
    for line in [
        "render(): Props & { id: string };",
        "render(): Props & { id: string }",
        "get(): A | { b: number };",
        "get(): A | { b: number } | { c: string }",
        "make(): (x: number) => { id: string };",
        "make(): () => { id: string }",
        "count(): { n: number };",
        "pick(): Array<{ id: string }>;",
        "pick(): Partial<T> & { id: string };",
    ] {
        for text in [format!("interface I {{\n  {line}\n}}\n"), format!("abstract class B {{\n  abstract {line}\n}}\n")] {
            let found = names("a.ts", &text);
            assert!(found.iter().all(|s| s.1 != "method"), "{text}: {found:?}");
        }
    }
}

#[test]
fn script_methods_with_union_generic_and_object_return_types_keep_their_bodies() {
    let text = "class Store {\n  get(): A | B { return this.a; }\n  map(): Map<string, number> { return this.m; }\n  count(): number { return this.items.length; }\n  nested(): Array<Map<K, V>> { return []; }\n  shape(): Props & { id: string } { return { ...this.p, id: '1' }; }\n  pick(): Array<{ id: string }> { return []; }\n  load(): Promise<A | undefined> {\n    return this.a;\n  }\n  make(): () => void {\n    return () => {};\n  }\n}\n";
    let found = names("a.ts", text);
    for (name, line) in [("get", 2), ("map", 3), ("count", 4), ("nested", 5), ("shape", 6)] {
        has(&found, name, "method", line, line);
    }
    has(&found, "pick", "method", 7, 7);
    has(&found, "load", "method", 8, 10);
    has(&found, "make", "method", 11, 13);
}

#[test]
fn one_line_bodies_with_trailing_comments_are_extracted() {
    for (path, text, name, line) in [
        ("a.cpp", "inline int Vec::cap() const { return c_; } // O(1)\n", "cap", 1),
        ("a.cpp", "class Vec {\n    int size() const { return n_; } /* fast */\n};\n", "size", 2),
        ("a.cpp", "int add(int a, int b) { return a + b; } /* sum */ // twice\n", "add", 1),
        ("a.cpp", "int run() { // starts here\n    return 1;\n}\n", "run", 1),
        ("A.java", "class Account {\n    public int getBalance() { return balance; } // getter\n}\n", "getBalance", 2),
        ("A.java", "class Account {\n    void reset() { n = 0; } /* clear */\n}\n", "reset", 2),
        ("a.ts", "class Cart {\n  count(): number { return this.items.length; } // size\n}\n", "count", 2),
        ("a.ts", "class Cart {\n  clear() { this.n = 0; } /* reset */\n}\n", "clear", 2),
    ] {
        let found = names(path, text);
        let end = if name == "run" { 3 } else { line };
        assert!(found.iter().any(|s| s.0 == name && s.2 == line && s.3 == end), "{text}: {found:?}");
    }
}

#[test]
fn declarations_with_commented_braces_after_them_stay_out() {
    for (path, text, name) in [
        ("a.cpp", "class Vec {\n    int size() const; // { ok }\n};\n", "size"),
        ("a.cpp", "int size() const; // { ok }\n", "size"),
        ("a.cpp", "int Vec::cap() const; /* { inline } */\n", "cap"),
        ("A.java", "interface Shape {\n    int area(); // iface\n    int side(); // { not a body }\n}\n", "area"),
        ("A.java", "interface Shape {\n    int side(); // { not a body }\n}\n", "side"),
        ("a.ts", "interface Counter {\n  size(): number; // { n }\n}\n", "size"),
    ] {
        let found = names(path, text);
        assert!(found.iter().all(|s| s.0 != name), "{text}: {found:?}");
    }
}

#[test]
fn ruby_nested_classes_and_modules_are_found_by_their_paths() {
    let text = "class Foo::Bar\n  def run\n    1\n  end\nend\nmodule A::B::C\n  def self.go\n    2\n  end\nend\n";
    let found = symbols("x.rb", text);
    let bar = found.iter().find(|symbol| symbol.name == "Bar").unwrap_or_else(|| panic!("{found:?}"));
    let c = found.iter().find(|symbol| symbol.name == "C").unwrap_or_else(|| panic!("{found:?}"));
    assert_eq!((bar.kind, bar.qualifier.as_deref(), bar.line, bar.end), ("class", Some("Foo"), 1, 5));
    assert_eq!((c.kind, c.qualifier.as_deref(), c.line, c.end), ("module", Some("A::B"), 6, 10));
    assert_eq!(lookup(&found, Some("Foo"), "Bar"), [bar]);
    assert_eq!(lookup(&found, None, "Bar"), [bar]);
    assert_eq!(lookup(&found, Some("B"), "C"), [c]);
    assert!(lookup(&found, Some("Bar"), "C").is_empty());
    let run = found.iter().find(|symbol| symbol.name == "run").unwrap();
    assert_eq!(lookup(&found, Some("Bar"), "run"), [run]);
    assert!(lookup(&found, Some("Foo"), "run").is_empty(), "Foo.run means a method of Foo, not of Foo::Bar");
    let go = found.iter().find(|symbol| symbol.name == "go").unwrap();
    assert_eq!(lookup(&found, Some("C"), "go"), [go]);
    for qualifier in ["A", "B", "Foo"] {
        assert!(lookup(&found, Some(qualifier), "go").is_empty(), "{qualifier}");
    }
}

#[test]
fn script_calls_with_callbacks_and_commented_declarations_are_not_methods() {
    for line in [
        "size(): number; // calls f() { }",
        "it(\"works\", function () {",
        "setTimeout(function () {",
        "test(\"a\", async function () {",
        "foo(\")\", function () {",
        "describe('a', () => { it('b', () => {}) })",
        "run(`)`, function () {",
    ] {
        let text = format!("class C {{\n  m() {{\n    {line}\n  }}\n}}\ninterface I {{\n  {line}\n}}\n");
        let found = names("a.ts", &text);
        let methods: Vec<_> = found.iter().filter(|s| s.1 == "method").map(|s| s.0.as_str()).collect();
        assert_eq!(methods, ["m"], "{line}: {found:?}");
    }
}

#[test]
fn script_methods_with_nested_parens_and_quoted_defaults_are_still_methods() {
    let text = "class C {\n  run(x = foo(1), cb = () => 2): number { return x; }\n  shape(): Props & { id: string } { return s; }\n  get items(): string[] { return []; }\n  open(s = \")\", t = '(', u = `)`) {\n    return s;\n  }\n  pick<T>(opts = {}): T { return opts as T; }\n  *gen(a = [1, (2)]) { yield a; }\n  esc(s = \"\\\")\") { return s; }\n  apply(opts: { a: number; b: string }): void { return; }\n  join(sep = `;`) { return sep; }\n}\n";
    let found = names("a.ts", text);
    for (name, line, end) in [("run", 2, 2), ("shape", 3, 3), ("items", 4, 4), ("open", 5, 7), ("pick", 8, 8), ("gen", 9, 9), ("esc", 10, 10), ("apply", 11, 11), ("join", 12, 12)] {
        has(&found, name, "method", line, end);
    }
}

#[test]
fn only_the_innermost_container_scopes_a_nested_definition() {
    let ruby = symbols("x.rb", "class Foo\n  def run\n  end\n  class Bar\n    def run\n    end\n  end\nend\n");
    let cpp = symbols("a.cpp", "namespace a {\nvoid run() {}\nnamespace b {\nvoid run() {}\n}\n}\n");
    for (found, outer, inner) in [(&ruby, "Foo", "Bar"), (&cpp, "a", "b")] {
        let run: Vec<_> = found.iter().filter(|symbol| symbol.name == "run").collect();
        let nested = found.iter().find(|symbol| symbol.name == inner).unwrap();
        assert_eq!(lookup(found, Some(outer), "run"), [run[0]], "{found:?}");
        assert_eq!(lookup(found, Some(inner), "run"), [run[1]], "{found:?}");
        assert_eq!(lookup(found, Some(outer), inner), [nested], "{found:?}");
        assert!(qualified_by(found, run[0], outer) && !qualified_by(found, run[0], inner));
        assert!(qualified_by(found, run[1], inner) && !qualified_by(found, run[1], outer));
    }
}

#[test]
fn same_line_spans_pick_the_shortest_container_and_ties_all_scope() {
    let at = |name: &str, line, end| Symbol { name: name.into(), qualifier: None, kind: "fn", line, end };
    let found = [at("Foo", 1, 9), at("Bar", 1, 5), at("run", 1, 5), at("Baz", 1, 5), at("go", 2, 3)];
    for (qualifier, expected) in [("Foo", vec![]), ("Bar", vec!["run", "Baz", "go"]), ("Baz", vec!["Bar", "run", "go"])] {
        let mut names = Vec::new();
        qualified_matches(&found, Some(qualifier), |_| true, &limit(), |symbol| names.push(symbol.name.as_str()));
        assert_eq!(names, expected, "{qualifier}");
    }
}

#[test]
fn script_methods_skip_block_comments_in_their_parameters() {
    for (text, method) in [
        ("class A {\n  run(a /* it's fine */) {\n  }\n}\n", true),
        ("class A {\n  run(a /* ) ; */, b) {\n  }\n}\n", true),
        ("class A {\n  run(a /* unterminated ) {\n  }\n}\n", false),
    ] {
        let found = symbols("a.ts", text);
        assert_eq!(found.iter().any(|symbol| symbol.name == "run" && symbol.kind == "method"), method, "{text}: {found:?}");
    }
}
