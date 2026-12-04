use super::*;

#[test]
fn nested_cpp_namespaces_answer_outline_symbols_and_reads() {
    let repo = Repo::new();
    repo.write("a.cpp", "namespace a::b {\nvoid run() {}\n}\nnamespace a::inline b::c {\nint go() { return 1; }\n}\n");
    let reply = assert_lookups(&repo, "a.cpp", &[("a::b", "namespace a::b {"), ("a::b::c", "namespace a::inline b::c {"), ("b::run", "void run() {}"), ("a::b::run", "void run() {}"), ("c::go", "int go() { return 1; }"), ("a::b::c::go", "int go() { return 1; }")]);
    let outline = reply["outline"][0]["text"].as_str().unwrap();
    for entry in ["class a::b 1-3", "function run 2-2", "class a::b::c 4-6", "function go 5-5"] {
        assert!(outline.contains(entry), "{entry}: {outline}");
    }
    assert_eq!(reply["read"][0]["from"], 1);
    assert_eq!(reply["read"][0]["to"], 3);
    assert_eq!(reply["read"][1]["from"], 4);
    assert_eq!(reply["read"][1]["to"], 6);
}

#[test]
fn cpp_one_line_and_template_definitions_answer_outline_symbols_and_reads() {
    let repo = Repo::new();
    repo.write("a.cpp", "class Vec {\n public:\n    int size() const { return n_; }\n    static int zero() { return 0; };\n    int size2() const;\n};\ninline int Vec::cap() const { return c_; }\nint Vec::len() const;\nFoo::Foo() : x_(0) { init(); }\nint add(int a, int b) { return a + b; }\nvoid sub(int a);\ntemplate <typename T>\nvoid Box<T>::put(T v) {\n    std::vector<int>::push_back(v);\n    Box<int>::helper();\n}\ntemplate <typename T>\nBox<T>::Box() {}\ntemplate <typename K, typename V>\ninline int Map<K, V>::size() const { return n_; }\n");
    let reply = assert_lookups(&repo, "a.cpp", &[
        ("Vec::size", "int size() const { return n_; }"),
        ("Vec::zero", "static int zero() { return 0; };"),
        ("Vec::cap", "inline int Vec::cap() const { return c_; }"),
        ("Foo::Foo", "Foo::Foo() : x_(0) { init(); }"),
        ("add", "int add(int a, int b) { return a + b; }"),
        ("Box::put", "void Box<T>::put(T v) {"),
        ("Box::Box", "Box<T>::Box() {}"),
        ("Map::size", "inline int Map<K, V>::size() const { return n_; }"),
    ]);
    let outline = reply["outline"][0]["text"].as_str().unwrap();
    for entry in ["  method size 3-3", "  method zero 4-4", "function cap 7-7", "function Foo 9-9", "function add 10-10", "function put 13-16", "function Box 18-18", "function size 20-20"] {
        assert!(outline.contains(entry), "{entry}: {outline}");
    }
    for absent in ["size2", "len", "sub", "push_back", "helper"] {
        assert!(!outline.contains(absent), "{absent}: {outline}");
    }
    let missing = repo.explore(json!({"symbols":["size2","len","sub","push_back","helper"]}));
    for at in 0..5 {
        assert_eq!(missing["symbols"][at]["definitions"], 0, "{missing}");
    }
}

#[test]
fn java_and_script_one_line_methods_answer_outline_symbols_and_reads() {
    let repo = Repo::new();
    repo.write("A.java", "class Account {\n    public int getBalance() { return balance; }\n    private static String id() { return \"x\"; }\n    public void reset() { count = 0; }\n}\ninterface Shape {\n    int area();\n    abstract void clear();\n}\n");
    let reply = assert_lookups(&repo, "A.java", &[
        ("Account.getBalance", "public int getBalance() { return balance; }"),
        ("id", "private static String id() { return \"x\"; }"),
        ("reset", "public void reset() { count = 0; }"),
    ]);
    assert_eq!(reply["outline"][0]["text"], "class Account 1-5\n  method getBalance 2-2\n  method id 3-3\n  method reset 4-4\nclass Shape 6-9\n");
    repo.write("a.ts", "class Cart {\n  count(): number { return this.items.length; }\n  get total(): number { return this.sum; }\n  set value(v: number) { this.v = v; }\n  private clear() { this.n = 0; }\n  async ping(): Promise<void> { await noop(); }\n  run() {\n    if (ok) { return 1; }\n    for (const x of xs) { f(x); }\n  }\n}\ninterface Counter {\n  size(): number;\n}\n");
    let reply = assert_lookups(&repo, "a.ts", &[
        ("Cart.count", "count(): number { return this.items.length; }"),
        ("total", "get total(): number { return this.sum; }"),
        ("value", "set value(v: number) { this.v = v; }"),
        ("clear", "private clear() { this.n = 0; }"),
        ("Cart.ping", "async ping(): Promise<void> { await noop(); }"),
    ]);
    assert_eq!(reply["outline"][0]["text"], "class Cart 1-11\n  method count 2-2\n  method total 3-3\n  method value 4-4\n  method clear 5-5\n  method ping 6-6\n  method run 7-10\ninterface Counter 12-14\n");
    let missing = repo.explore(json!({"symbols":["area","size"]}));
    assert_eq!(missing["symbols"][0]["definitions"], 0, "{missing}");
    assert_eq!(missing["symbols"][1]["definitions"], 0, "{missing}");
}

#[test]
fn script_object_type_declarations_and_trailing_comments_answer_outline_and_symbols() {
    let repo = Repo::new();
    repo.write("a.ts", "interface View {\n  render(): Props & { id: string };\n  get(): A | { b: number };\n  make(): (x: number) => { id: string };\n  draw(): Props & { id: string }\n  size(): number; // { n }\n}\nclass Store {\n  get(): A | B { return this.a; }\n  count(): number { return this.items.length; } // size\n}\n");
    let reply = assert_lookups(&repo, "a.ts", &[("Store.get", "get(): A | B { return this.a; }"), ("count", "count(): number { return this.items.length; } // size")]);
    assert_eq!(reply["outline"][0]["text"], "interface View 1-7\nclass Store 8-11\n  method get 9-9\n  method count 10-10\n");
    let missing = repo.explore(json!({"symbols":["render","make","draw","size"]}));
    for at in 0..4 {
        assert_eq!(missing["symbols"][at]["definitions"], 0, "{missing}");
    }
}

#[test]
fn cpp_and_java_one_liners_with_trailing_comments_answer_outline_and_symbols() {
    let repo = Repo::new();
    repo.write("a.cpp", "class Vec {\n    int size() const { return n_; } /* fast */\n    int used() const; // { ok }\n};\ninline int Vec::cap() const { return c_; } // O(1)\n");
    let reply = assert_lookups(&repo, "a.cpp", &[("Vec::size", "int size() const { return n_; } /* fast */"), ("Vec::cap", "inline int Vec::cap() const { return c_; } // O(1)")]);
    assert_eq!(reply["outline"][0]["text"], "class Vec 1-4\n  method size 2-2\nfunction cap 5-5\n");
    repo.write("A.java", "class Account {\n    public int getBalance() { return balance; } // getter\n}\ninterface Shape {\n    int area(); // iface\n}\n");
    let reply = assert_lookups(&repo, "A.java", &[("Account.getBalance", "public int getBalance() { return balance; } // getter")]);
    assert_eq!(reply["outline"][0]["text"], "class Account 1-3\n  method getBalance 2-2\nclass Shape 4-6\n");
    let missing = repo.explore(json!({"symbols":["used","area"]}));
    assert_eq!(missing["symbols"][0]["definitions"], 0, "{missing}");
    assert_eq!(missing["symbols"][1]["definitions"], 0, "{missing}");
}

#[test]
fn ruby_nested_classes_and_modules_answer_outline_symbols_reads_and_hits() {
    let repo = Repo::new();
    repo.write("x.rb", "class Foo::Bar\n  def run\n    needle\n  end\nend\nmodule A::B::C\n  def self.go\n    needle\n  end\nend\n");
    let reply = assert_lookups(&repo, "x.rb", &[("Foo::Bar", "class Foo::Bar"), ("A::B::C", "module A::B::C"), ("Bar.run", "def run"), ("Foo::Bar.run", "def run"), ("Foo::Bar#run", "def run"), ("C.go", "def self.go"), ("A::B::C.go", "def self.go")]);
    assert_eq!(reply["outline"][0]["text"], "class Foo::Bar 1-5\n  method run 2-4\nmodule A::B::C 6-10\n  method go 7-9\n");
    assert_eq!((&reply["read"][0]["from"], &reply["read"][0]["to"]), (&json!(1), &json!(5)), "{reply}");
    assert_eq!((&reply["read"][1]["from"], &reply["read"][1]["to"]), (&json!(6), &json!(10)), "{reply}");
    let plain = repo.explore(json!({"symbols":["Bar","C"],"read":["x.rb#Bar"]}));
    assert_eq!(plain["symbols"][0]["definitions"], 1, "{plain}");
    assert_eq!(plain["symbols"][1]["definitions"], 1, "{plain}");
    assert_eq!(plain["read"][0]["from"], 1, "{plain}");
    // A hit right inside a container (no method around it) is labelled with its full path.
    repo.write("y.rb", "class Foo::Bar\n  NEEDLE = 1\nend\nmodule A::B::C\n  NEEDLE = 2\nend\n");
    let found = repo.explore(json!({"search":["NEEDLE"],"glob":["y.rb"]}));
    let text = found["search"][0]["text"].as_str().unwrap();
    assert!(text.contains("@ Foo::Bar 1-3\n"), "{text}");
    assert!(text.contains("@ A::B::C 4-6\n"), "{text}");
}

#[test]
fn an_outer_name_never_reaches_into_a_nested_container() {
    let repo = Repo::new();
    repo.write("x.rb", "class Foo\n  def run\n    :outer\n  end\nend\nclass Foo::Bar\n  def run\n    :inner\n  end\nend\n");
    let lookups = [("Foo.run", 2), ("Foo#run", 2), ("Foo::Bar.run", 7), ("Foo::Bar#run", 7), ("Bar#run", 7)];
    let reply = assert_lookups(&repo, "x.rb", &lookups.map(|(name, _)| (name, "def run")));
    for (at, (name, line)) in lookups.into_iter().enumerate() {
        assert!(reply["symbols"][at]["text"].as_str().unwrap().contains(&format!("{line}-{} method def run", line + 2)), "{name}: {reply}");
        assert_eq!((&reply["read"][at]["from"], &reply["read"][at]["to"]), (&json!(line), &json!(line + 2)), "x.rb#{name}: {reply}");
    }
    repo.write("a.cpp", "namespace a {\nvoid run() { outer(); }\n}\nnamespace a::b {\nvoid run() { inner(); }\n}\n");
    assert_lookups(&repo, "a.cpp", &[("a::run", "outer();"), ("a::b::run", "inner();"), ("b::run", "inner();")]);
}

#[test]
fn search_hits_inside_nested_cpp_namespaces_show_the_full_path() {
    let repo = Repo::new();
    repo.write("a.cpp", "namespace a::b {\nint needle = 1;\n}\nnamespace x {\nint needle = 2;\n}\n");
    let found = repo.explore(json!({"search":["needle"],"glob":["a.cpp"]}));
    let text = found["search"][0]["text"].as_str().unwrap();
    assert!(text.contains("@ a::b 1-3\n2:int needle = 1;\n"), "{text}");
    assert!(text.contains("@ x 4-6\n5:int needle = 2;\n"), "{text}");
    assert!(!text.contains("@ b "), "{text}");
}

#[test]
fn nested_containers_scope_like_their_compact_spellings() {
    let repo = Repo::new();
    repo.write("x.rb", "class Foo\n  def run\n    :outer\n  end\n  class Bar\n    def run\n      :inner\n    end\n  end\nend\n");
    let lookups = [("Foo.run", 2), ("Foo#run", 2), ("Bar.run", 6), ("Bar#run", 6), ("Foo::Bar#run", 6), ("Foo::Bar.run", 6)];
    let reply = assert_lookups(&repo, "x.rb", &lookups.map(|(name, _)| (name, "def run")));
    for (at, (name, line)) in lookups.into_iter().enumerate() {
        assert_eq!((&reply["read"][at]["from"], &reply["read"][at]["to"]), (&json!(line), &json!(line + 2)), "x.rb#{name}: {reply}");
    }
    assert_lookups(&repo, "x.rb", &[("Foo::Bar", "class Bar")]);
    repo.write("m.rb", "module A\n  def go\n    :outer\n  end\n  module B\n    def go\n      :inner\n    end\n  end\nend\n");
    let reply = assert_lookups(&repo, "m.rb", &[("A.go", "def go"), ("B.go", "def go"), ("A::B.go", "def go"), ("A::B", "module B")]);
    for (at, body) in [":outer", ":inner", ":inner"].into_iter().enumerate() {
        assert!(reply["read"][at]["text"].as_str().unwrap().contains(body), "{reply}");
    }
    repo.write("a.cpp", "namespace a {\nvoid run() { outer(); }\nnamespace b {\nvoid run() { inner(); }\n}\n}\n");
    assert_lookups(&repo, "a.cpp", &[("a::run", "outer();"), ("b::run", "inner();"), ("a::b::run", "inner();"), ("a::b", "namespace b {")]);
}

#[test]
fn php_namespaced_reads_split_at_the_file() {
    let repo = Repo::new();
    repo.write("src/Foo.php", "<?php\nnamespace App\\Models;\nclass User {\n    public function save() { return 1; }\n}\nclass Post {\n    public function save() { return 2; }\n}\n");
    let reply = repo.explore(json!({"read":["src/Foo.php#App\\Models\\User::save", "src/Foo.php#\\App\\User::save", "src/Foo.php#Post::save"]}));
    for (at, body) in ["return 1;", "return 1;", "return 2;"].into_iter().enumerate() {
        assert!(reply["read"][at].get("error").is_none(), "{reply}");
        assert!(reply["read"][at]["text"].as_str().unwrap().contains(body), "{reply}");
    }
}

#[test]
fn hash_named_files_and_folders_read_their_symbols() {
    let repo = Repo::new();
    let ruby = "class Foo\n  def bar\n    :bar\n  end\nend\ndef run\n  :run\nend\n";
    let mut files = vec!["a#1.rb", "dir#1/foo.rb", "app/foo.rb"];
    // A literal `\` is a file-name character off Windows, standing in for a Windows path.
    if cfg!(unix) {
        files.push("dir#1\\foo.rb");
    }
    for file in &files {
        repo.write(file, ruby);
    }
    let mut reads = vec!["a#1.rb#Foo#bar", "dir#1/foo.rb#run", "app/foo.rb#Foo#bar"];
    if cfg!(unix) {
        reads.push("dir#1\\foo.rb#Foo#bar");
    }
    let reply = repo.explore(json!({ "read": reads }));
    for (at, raw) in reads.iter().enumerate() {
        let item = &reply["read"][at];
        assert!(item.get("error").is_none(), "{raw}: {reply}");
        assert_eq!(item["path"], json!(files[at]), "{raw}: {reply}");
        let body = if raw.ends_with("#run") { ":run" } else { ":bar" };
        assert!(item["text"].as_str().unwrap().contains(body), "{raw}: {reply}");
    }
    let missing = repo.explore(json!({"read":["gone#1\\foo.rb#Foo#bar", "gone/Foo.php#App\\Models\\User::save"]}));
    for at in 0..2 {
        assert_eq!(missing["read"][at]["error"], json!("File not found."), "{missing}");
    }
}
