use std::time::Instant;

use super::resolve::file_data;
use super::*;

fn data(path: &str, source: &str) -> FileGraphData {
    let adapter = adapter_for_ext("rs").unwrap();
    // A declaration is found only at the start of a line.
    let source = source
        .replace("{ fn ", "{\nfn ")
        .replace("{ pub fn ", "{\npub fn ")
        .replace("} fn ", "}\nfn ")
        .replace("} }", "}\n}");
    file_data(path, &source, "rs", adapter, None).unwrap()
}

fn graph(files: &[(&str, &str)]) -> SymbolGraph {
    let data = files.iter().map(|(p, s)| data(p, s)).collect();
    SymbolGraph::from_files(data)
}

fn label(g: &SymbolGraph, i: usize) -> String {
    let n = &g.nodes()[i];
    match &n.owner {
        Some(owner) => format!("{owner}::{}", n.name),
        None => n.name.clone(),
    }
}

/// `from>to:tier` of every edge.
fn edges(g: &SymbolGraph) -> Vec<String> {
    let edge = |e: &GraphEdge| {
        let (from, to) = (label(g, e.from), label(g, e.to));
        format!("{from}>{to}:{}", e.tier.confidence())
    };
    g.edges().map(edge).collect()
}

fn ask(g: &SymbolGraph, symbol: &str, mode: QueryMode, depth: usize, min: f64) -> GraphAnswer {
    g.query(&GraphQuery {
        symbol: symbol.to_string(),
        file: None,
        mode,
        depth,
        min_confidence: min,
    })
    .unwrap()
}

/// `name@depth` of the hops of the only match.
fn hops(g: &SymbolGraph, symbol: &str, mode: QueryMode, depth: usize, min: f64) -> Vec<String> {
    let answer = ask(g, symbol, mode, depth, min);
    assert_eq!(answer.total, 1, "{answer:?}");
    let hop = |h: &Hop| format!("{}@{}", label(g, h.node), h.depth);
    answer.matches[0].hops.iter().map(hop).collect()
}

#[test]
fn every_tier_is_reached() {
    let g = graph(&[
        (
            "a/src/lib.rs",
            "use crate::other::imported;\nfn local() {}\n\
             fn top(s: a::other::Thing, x: X) {\n    local();\n    imported();\n    s.work();\n    x.near();\n    x.far();\n}\n",
        ),
        (
            "a/src/other.rs",
            "pub fn imported() {}\npub struct Thing;\nimpl Thing { pub fn work(&self) {} }\n\
             pub struct N;\nimpl N { pub fn near(&self) {} }\n",
        ),
        ("b/src/lib.rs", "pub struct F;\nimpl F { pub fn far(&self) {} }\n"),
    ]);
    assert_eq!(
        edges(&g),
        [
            "top>local:0.98",
            "top>imported:0.92",
            "top>Thing::work:0.9",
            "top>N::near:0.65",
            "top>F::far:0.65",
        ]
    );
}

#[test]
fn shared_names_stay_ambiguous() {
    let g = graph(&[(
        "src/lib.rs",
        "struct A;\nstruct B;\nimpl A { fn new() -> A { A } fn run(&self) {} fn build(&self) {} }\n\
         impl B { fn new() -> B { B } fn run(&self) {} fn build(&self) {} }\n\
         fn top(x: X) {\n    x.new();\n    x.run();\n    x.build();\n}\n",
    )]);
    assert!(edges(&g).is_empty(), "{:?}", edges(&g));
    let answer = ask(&g, "A::build", QueryMode::Callers, 1, 0.6);
    assert_eq!(answer.matches[0].hidden, 1);
    assert!(answer.matches[0].hops.is_empty());
    assert_eq!(hops(&g, "A::build", QueryMode::Callers, 1, 0.4), ["top@1"]);
    assert_eq!(
        hops(&g, "top", QueryMode::Callees, 1, 0.4),
        [
            "A::new@1",
            "A::run@1",
            "A::build@1",
            "B::new@1",
            "B::run@1",
            "B::build@1"
        ]
    );
    assert_eq!(
        ask(&g, "top", QueryMode::Callees, 1, 0.6).matches[0].hidden,
        3
    );
}

#[test]
fn a_std_name_on_an_unknown_receiver_is_hidden_and_counted() {
    let g = graph(&[(
        "src/lib.rs",
        "struct A;\nimpl A { fn len(&self) -> usize { 0 } }\nfn top(x: X) { x.len(); }\nfn known(a: A) { a.len(); }\nfn outside(v: Vec<A>, s: String) { v.len(); s.len(); }\n",
    )]);
    assert_eq!(edges(&g), ["known>A::len:0.98"]);
    assert_eq!(
        ask(&g, "A::len", QueryMode::Callers, 1, 0.6).matches[0].hidden,
        1
    );
}

#[test]
fn recursion_terminates_in_all_modes() {
    let g = graph(&[(
        "src/lib.rs",
        "fn a() { b(); }\nfn b() { a(); }\nfn s() { s(); }\n",
    )]);
    for mode in [QueryMode::Callers, QueryMode::Callees, QueryMode::Impact] {
        for min in [0.4, 0.6] {
            assert_eq!(hops(&g, "a", mode, 9, min), ["b@1", "a@2"]);
            assert_eq!(hops(&g, "s", mode, 9, min), ["s@1"]);
        }
    }
}

#[test]
fn a_call_through_a_trait_reaches_its_declaration() {
    let g = graph(&[(
        "src/lib.rs",
        "trait Act {\n    fn act(&self);\n    fn twice(&self) {}\n}\nstruct A;\nstruct B;\n\
         impl Act for A { fn act(&self) {} }\nimpl Act for B { fn act(&self) {} }\n\
         impl<T: Act> Act for Box<T> { fn act(&self) {} }\n\
         fn dynamic(x: Box<dyn Act>) { x.act(); }\nfn generic<T: Act>(x: &T) { x.act(); }\n\
         fn unknown(x: X) { x.act(); }\nfn fixed(a: A) { a.act(); a.twice(); }\n",
    )]);
    assert_eq!(
        edges(&g),
        [
            "dynamic>Act::act:0.98",
            "generic>Act::act:0.65",
            "unknown>Act::act:0.65",
            "fixed>Act::twice:0.65",
            "fixed>A::act:0.98",
        ]
    );
    assert_eq!(
        ask(&g, "A::act", QueryMode::Callers, 1, 0.6).matches[0].trait_callers,
        3
    );
}

#[test]
fn a_method_that_a_type_gets_from_a_trait_is_counted_when_unsure() {
    let g = graph(&[(
        "src/lib.rs",
        "trait P {\n    fn go(&self) {}\n    fn clone(&self) {}\n}\ntrait Q {\n    fn go(&self) {}\n}\n\
         struct C;\nimpl P for C {}\nfn top(c: C) {\n    c.go();\n}\nfn copy(c: C) {\n    c.clone();\n}\n",
    )]);
    assert_eq!(reached(&g, "P::go", QueryMode::Callers, 1, 0.6), "hidden 1");
    assert_eq!(
        reached(&g, "P::clone", QueryMode::Callers, 1, 0.6),
        "hidden 1"
    );
}

#[test]
fn conversions_of_one_type_are_not_one_target() {
    let g = graph(&[
        (
            "src/lib.rs",
            "struct T;\nimpl From<u8> for T { fn from(x: u8) -> T { T } }\nfn top() { T::from(1); }\n",
        ),
        (
            "src/more.rs",
            "impl From<u16> for T { fn from(x: u16) -> T { T } }\n",
        ),
    ]);
    assert!(edges(&g).is_empty(), "{:?}", edges(&g));
    assert_eq!(
        ask(&g, "T::from", QueryMode::Callers, 1, 0.6).matches[0].hidden,
        1
    );
}

#[test]
fn imports_aliases_reexports_and_globs_are_followed() {
    let g = graph(&[
        (
            "k/src/lib.rs",
            "pub use inner::deep;\nmod inner;\nmod other;\npub fn base() {}\n\
             mod tests {\n    use super::*;\n    #[test]\n    fn t() { base(); }\n}\n",
        ),
        ("k/src/inner.rs", "pub fn deep() {}\n"),
        ("k/src/other.rs", "pub fn deep() {}\npub fn named() {}\n"),
        (
            "u/src/lib.rs",
            "use k::deep;\nuse k::other::named as short;\nuse serde_json::base;\n\
             fn top() { deep(); short(); base(); std::fs::named(); }\n",
        ),
    ]);
    // A re-export is not followed, so one of two functions `deep` stays ambiguous.
    assert_eq!(edges(&g), ["t>base:0.98", "top>named:0.92"]);
    assert!(g.nodes()[g.edges().next().unwrap().from].is_test);
}

#[test]
fn types_of_one_name_are_told_apart() {
    let other = "pub struct S;\nimpl S { pub fn go() {} }\nfn here() { S::go(); }\n";
    let g = graph(&[
        ("a/src/s.rs", other),
        ("b/src/s.rs", other),
        ("c/src/lib.rs", "use b::s::S;\nfn there() { S::go(); }\n"),
        ("d/src/lib.rs", "fn lost() { S::go(); }\n"),
    ]);
    let to: Vec<(&str, &str)> = g
        .edges()
        .map(|e| {
            (
                g.nodes()[e.from].file.as_str(),
                g.nodes()[e.to].file.as_str(),
            )
        })
        .collect();
    assert_eq!(
        to,
        [
            ("a/src/s.rs", "a/src/s.rs"),
            ("b/src/s.rs", "b/src/s.rs"),
            ("c/src/lib.rs", "b/src/s.rs"),
        ]
    );
}

#[test]
fn several_declarations_of_one_name_are_counted() {
    let twins = "#[cfg(unix)]\nfn os() {}\n#[cfg(windows)]\nfn os() {}\nfn top() {\n    os();\n}\n";
    let args = "struct W<T>(T);\nimpl W<Open> {\n    fn os(&self) {}\n}\nimpl W<Shut> {\n    fn os(&self) {}\n}\nfn top(w: W<Open>) {\n    w.os();\n}\n";
    for source in [twins, args] {
        let g = graph(&[("src/lib.rs", source)]);
        assert!(edges(&g).is_empty());
        let answer = ask(&g, "os", QueryMode::Callers, 1, 0.6);
        assert_eq!(answer.total, 2);
        assert!(answer.matches.iter().all(|m| m.hidden == 1), "{answer:?}");
    }
}

#[test]
fn receivers_follow_fields_results_and_wrappers() {
    let g = graph(&[(
        "src/lib.rs",
        "struct Item;\nimpl Item { fn hit(&self) {} }\nstruct Other;\nimpl Other { fn hit(&self) {} }\n\
         struct Holder { items: Vec<Arc<Item>> }\n\
         impl Holder { fn make() -> Result<Self> { todo() } }\n\
         fn top() {\n    let h = Holder::make().unwrap();\n    for i in h.items.iter() {\n        i.hit();\n    }\n}\n",
    )]);
    assert_eq!(edges(&g), ["top>Holder::make:0.98"]);
    // What `iter()` gives is not known, so the call of `hit` is counted.
    assert_eq!(
        reached(&g, "Item::hit", QueryMode::Callers, 1, 0.6),
        "hidden 1"
    );
}

#[test]
fn symbols_are_matched_by_suffix_and_file() {
    let g = graph(&[
        ("a/src/x.rs", "struct S;\nimpl S { fn go(&self) {} }\n"),
        ("b/src/y.rs", "fn go() {}\n"),
    ]);
    let total = |symbol: &str, file: Option<&str>| {
        let query = GraphQuery {
            symbol: symbol.to_string(),
            file: file.map(str::to_string),
            mode: QueryMode::Callers,
            depth: 1,
            min_confidence: 0.6,
        };
        g.query(&query).map(|a| a.total)
    };
    for (symbol, expected) in [
        ("go", 2),
        ("S::go()", 1),
        ("x.S.go", 1),
        ("a::x::S::go", 1),
        ("y::S::go", 0),
    ] {
        assert_eq!(total(symbol, None).unwrap(), expected, "{symbol}");
    }
    assert_eq!(total("go", Some("src/y.rs")).unwrap(), 1);
    assert_eq!(total("go", Some("rc/y.rs")).unwrap(), 0);
    assert!(total("go", Some("../y.rs")).is_err());
}

#[test]
fn subsystem_edges_count_calls_between_subsystems() {
    let mut g = graph(&[
        ("a/src/lib.rs", "pub fn x() {}\nfn own() { x(); }\n"),
        (
            "b/src/lib.rs",
            "fn y() { a::x(); a::x(); }\nfn z() {\n    a::x();\n}\n",
        ),
    ]);
    let listed = |name: &str| (format!("{name}/src/lib.rs"), name.to_string());
    g.subsystems = BTreeMap::from([listed("a"), listed("b")]);
    let expected = BTreeMap::from([(("b".to_string(), "a".to_string()), 2)]);
    assert_eq!(g.subsystem_edges(0.6), expected);
    assert!(g.subsystem_edges(0.99).is_empty());
}

#[test]
fn the_order_of_files_does_not_matter() {
    let files = [
        (
            "a/src/lib.rs",
            "pub fn x() {}\nfn own(v: V) { x(); v.step(); }\n",
        ),
        (
            "b/src/lib.rs",
            "struct S;\nimpl S { fn step(&self) { a::x(); } }\n",
        ),
        (
            "c/src/lib.rs",
            "struct T;\nimpl T { fn step(&self) { a::x(); } }\n",
        ),
    ];
    let mut reversed = files;
    reversed.reverse();
    let (one, two) = (graph(&files), graph(&reversed));
    assert_eq!(one.nodes(), two.nodes());
    assert_eq!(one.edges, two.edges);
    let answer = |g: &SymbolGraph| ask(g, "x", QueryMode::Impact, 3, 0.4);
    assert_eq!(answer(&one), answer(&two));
}

#[test]
fn build_reads_safe_files_and_counts_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "fn a() {}\nfn b() { a(); }\n").unwrap();
    std::fs::write(dir.path().join("x.ts"), "function f() {}\n").unwrap();
    std::fs::write(dir.path().join("bad.rs"), [0xff, 0xfe]).unwrap();
    let files = [
        "lib.rs",
        "x.ts",
        "y.java",
        "z.vue",
        "bad.rs",
        "gone.rs",
        "README.md",
    ]
    .map(str::to_string);
    let g = SymbolGraph::build(dir.path(), &files, None);
    assert_eq!(g.edges().count(), 1);
    let count = |exts: [&str; 3]| BTreeMap::from(exts.map(|ext| (ext.to_string(), 1)));
    let coverage = Coverage {
        files: 1,
        unsupported: count(["java", "ts", "vue"]),
        unreadable: ["bad.rs", "gone.rs"].map(str::to_string).to_vec(),
    };
    assert_eq!(g.coverage, coverage);
}

/// Time to parse, resolve and query `n` functions of one name and `n` calls of it.
fn crowd(n: usize) -> f64 {
    let mut source = String::from("struct S;\n");
    for i in 0..n {
        source.push_str(&format!(
            "impl S{i} {{ fn go(&self) {{}} }}\nfn same() {{}}\n"
        ));
    }
    source.push_str("fn top(x: X) {\n");
    source.push_str(&"    x.go();\n    same();\n".repeat(n));
    source.push_str("}\n");
    let start = Instant::now();
    let g = graph(&[("src/lib.rs", &source)]);
    assert_eq!(g.edges().count(), 0);
    for (symbol, mode) in [
        ("go", QueryMode::Callers),
        ("same", QueryMode::Impact),
        ("top", QueryMode::Callees),
    ] {
        assert!(ask(&g, symbol, mode, 5, 0.4).total >= 1);
    }
    start.elapsed().as_secs_f64()
}

#[test]
fn many_same_names_do_not_grow_quadratically() {
    let (small, big) = (crowd(5_000), crowd(20_000));
    assert!(big < small * 10.0 + 0.5, "{small} -> {big}");
}

/// Two declarations `hit`; the query for the real one must list the call of `top` or count it
/// as hidden, and nothing is left once the call is removed.
fn honest(files: &[(&str, &str)], call: &str, symbol: &str) {
    let ask_with = |text: &str| {
        let filled: Vec<(&str, String)> = files
            .iter()
            .map(|(p, s)| (*p, s.replace("CALL", text)))
            .collect();
        let filled: Vec<(&str, &str)> = filled.iter().map(|(p, s)| (*p, s.as_str())).collect();
        ask(&graph(&filled), symbol, QueryMode::Callers, 1, 0.6)
    };
    let found = &ask_with(call).matches[0];
    assert!(!found.hops.is_empty() || found.hidden > 0, "silent: {call}");
    let found = &ask_with("").matches[0];
    assert_eq!((found.hops.len(), found.hidden), (0, 0), "without {call}");
}

const TWO_METHODS: &str = "pub struct Aa;\nimpl Aa {\n    pub fn hit(&self) {}\n}\n\
    pub struct Bb;\nimpl Bb {\n    pub fn hit(&self) {}\n}\n";

fn honest_method(top: &str, call: &str) {
    let source = format!("{TWO_METHODS}{top}\n");
    honest(&[("src/lib.rs", &source)], call, "Aa::hit");
}

#[test]
fn a_closure_parameter_is_not_dropped() {
    let top = "fn top(r: Result<String, Aa>) {\n    r.map_err(|e| { CALL });\n}";
    honest_method(top, "e.hit()");
}

#[test]
fn a_match_arm_binding_is_not_dropped() {
    let top = "fn top(r: Option<Aa>) {\n    match r {\n        Some(x) => { CALL }\n        None => {}\n    }\n}";
    honest_method(top, "x.hit()");
}

#[test]
fn a_generic_parameter_is_not_dropped() {
    let top = "trait Act {}\ntrait Go: Act {}\nfn top<T: Go>(x: T) {\n    CALL;\n}";
    honest_method(top, "x.hit()");
}

#[test]
fn a_method_a_known_type_lacks_is_not_dropped() {
    let top = "struct Holder;\nfn top(h: Holder) {\n    CALL;\n}";
    honest_method(top, "h.hit()");
}

#[test]
fn a_glob_import_is_not_dropped() {
    honest(
        &[
            ("a/src/x.rs", "pub fn hit() {}\n"),
            ("a/src/y.rs", "pub fn hit() {}\n"),
            ("a/src/prelude.rs", "pub use crate::x::hit;\n"),
            (
                "b/src/lib.rs",
                "use a::prelude::*;\nfn top() {\n    CALL;\n}\n",
            ),
        ],
        "hit()",
        "a::x::hit",
    );
}

#[test]
fn a_reexport_is_not_dropped() {
    honest(
        &[
            ("a/src/x.rs", "pub fn hit() {}\n"),
            ("a/src/y.rs", "pub fn hit() {}\n"),
            ("f/src/lib.rs", "pub use a::x::*;\n"),
            ("b/src/lib.rs", "fn top() {\n    CALL;\n}\n"),
        ],
        "f::hit()",
        "a::x::hit",
    );
}

type Files<'a> = &'a [(&'a str, &'a str)];

/// `from>file` of every edge.
fn targets(g: &SymbolGraph) -> Vec<String> {
    let edge = |e: &GraphEdge| format!("{}>{}", label(g, e.from), g.nodes()[e.to].file);
    g.edges().map(edge).collect()
}

const CONFIG: &str =
    "pub struct Config;\nimpl Config {\n    pub fn new() {}\n    pub fn load(&self) {}\n}\n";

#[test]
fn imports_and_written_paths_choose_the_target() {
    let run = "pub fn run() {}\n";
    let get = format!("{CONFIG}pub fn get() -> Config {{ Config }}\n");
    let top = format!("{CONFIG}fn top() {{\n    crate::a::get().load();\n}}\n");
    let written = format!(
        "mod b;\nuse b::Config as Other;\n{CONFIG}fn top() {{\n    b::Config::new();\n    Other::new();\n    Config::new();\n}}\n"
    );
    let table: [(Files, &[&str]); 7] = [
        // Two imports of one name in one block: cfg twins.
        (
            &[
                ("src/lib.rs", "use unix::run;\nuse windows::run;\nfn top() {\n    run();\n}\n"),
                ("src/unix.rs", run),
                ("src/windows.rs", run),
            ],
            &[],
        ),
        // An import inside a block is for that block only, and wins over the module there.
        (
            &[
                (
                    "src/lib.rs",
                    "use a::run;\nfn top() {\n    run();\n}\nmod inner {\n    use crate::b::run;\n    fn deep() {\n        run();\n    }\n}\n",
                ),
                ("src/a.rs", run),
                ("src/b.rs", run),
            ],
            &["top>src/a.rs", "deep>src/b.rs"],
        ),
        (
            &[(
                "src/lib.rs",
                "fn run() {}\nmod outer {\n    pub fn run() {}\n    mod inner {\n        use super::run;\n        fn deep() {\n            run();\n        }\n    }\n}\n",
            )],
            &["deep>src/lib.rs"],
        ),
        // A type is read with the imports of the place that wrote it.
        (
            &[("src/a.rs", &get), ("src/b.rs", &top)],
            &["top>src/a.rs", "top>src/a.rs"],
        ),
        (
            &[("src/lib.rs", &written), ("src/b.rs", CONFIG)],
            &["top>src/b.rs", "top>src/b.rs", "top>src/lib.rs"],
        ),
        // A head that only names a module elsewhere is not evidence.
        (
            &[
                ("a/src/deep/util.rs", "pub fn go() {}\n"),
                ("b/src/lib.rs", "fn top() {\n    util::go();\n}\n"),
            ],
            &[],
        ),
        // A project impl for an external type.
        (
            &[(
                "src/lib.rs",
                "use std::path::PathBuf;\ntrait Shout {\n    fn shout(&self) {}\n}\nimpl Shout for PathBuf {\n    fn shout(&self) {}\n}\nfn top(p: PathBuf) {\n    p.shout();\n}\n",
            )],
            &["top>src/lib.rs"],
        ),
    ];
    for (files, want) in table {
        assert_eq!(targets(&graph(files)), want, "{files:?}");
    }
}

#[test]
fn a_call_is_dropped_only_on_evidence() {
    // The call in `top`, and whether the caller of `symbol` must be listed or counted.
    let table = [
        (
            "fn top(v: Vec<u8>) {\n    v.twice();\n}",
            "Ext::twice",
            true,
        ),
        ("fn top(h: Holder) {\n    h.twice();\n}", "Ext::twice", true),
        ("fn top(h: Holder) {\n    h.clone();\n}", "Ext::clone", true),
        ("fn top(v: Vec<u8>) {\n    v.hit();\n}", "Aa::hit", false),
        ("fn top() {\n    clap::hit();\n}", "hit", false),
    ];
    for (top, symbol, listed) in table {
        let source = format!(
            "trait Ext {{\n    fn twice(&self) {{}}\n    fn clone(&self) {{}}\n}}\nstruct Holder;\nstruct Aa;\nimpl Aa {{\n    fn hit(&self) {{}}\n}}\nfn hit() {{}}\n{top}\n"
        );
        let answer = ask(
            &graph(&[("src/lib.rs", &source)]),
            symbol,
            QueryMode::Callers,
            1,
            0.6,
        );
        let found = answer
            .matches
            .iter()
            .any(|m| !m.hops.is_empty() || m.hidden > 0);
        assert_eq!(found, listed, "{top}");
    }
}

#[test]
fn packages_are_named_by_their_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\n[lib]\nname = \"my_crate\"\n",
        ),
        (
            "src/util.rs",
            "pub fn go() {}\npub struct Command;\nimpl Command {\n    pub fn new() {}\n}\n",
        ),
        (
            "src/cli.rs",
            "use clap::Command;\nfn top() {\n    Command::new();\n}\n",
        ),
        ("tests/t.rs", "fn t() {\n    my_crate::util::go();\n}\n"),
        (
            "crates/searcher/Cargo.toml",
            "[package]\nname = \"grep-searcher\"\n",
        ),
        ("crates/searcher/src/lib.rs", "pub fn scan() {}\n"),
        (
            "crates/cli/src/main.rs",
            "fn main() {\n    grep_searcher::scan();\n}\n",
        ),
        // A package with its own manifest below `examples/`.
        ("examples/demo/Cargo.toml", "[package]\nname = \"demo\"\n"),
        ("examples/demo/src/lib.rs", "pub mod part;\n"),
        ("examples/demo/src/part.rs", "pub fn only() {}\n"),
        (
            "examples/demo/src/main.rs",
            "fn run() {\n    demo::part::only();\n}\n",
        ),
    ];
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let g = SymbolGraph::build(dir.path(), &files.map(|f| f.0.to_string()), None);
    assert_eq!(
        targets(&g),
        [
            "main>crates/searcher/src/lib.rs",
            "run>examples/demo/src/part.rs",
            "t>src/util.rs"
        ]
    );
    let scan = g.nodes().iter().find(|n| n.name == "scan").unwrap();
    assert_eq!(scan.module, ["grep_searcher"]);
}

#[test]
fn wrappers_and_bounds_are_looked_through() {
    for ty in [
        "Arc<dyn Visit + Send + Sync>",
        "&(dyn Visit + Send)",
        "Vec<Box<dyn Visit + Send>>",
        "MutexGuard<Store>",
        "LazyLock<Store>",
        "std::cell::RefMut<Store>",
    ] {
        let value = if ty.starts_with("Vec") { "v[0]" } else { "v" };
        let source = format!(
            "trait Visit {{\n    fn visit(&self) {{}}\n}}\nstruct Store;\nimpl Store {{\n    fn visit(&self) {{}}\n}}\nfn top(v: {ty}) {{\n    {value}.visit();\n}}\n"
        );
        let owner = match ty.contains("Store") {
            true => "Store",
            false => "Visit",
        };
        let g = graph(&[("src/lib.rs", &source)]);
        assert_eq!(edges(&g), [format!("top>{owner}::visit:0.98")], "{ty}");
    }
}

/// `name<via` of the hops, then the hidden count.
fn reached(g: &SymbolGraph, symbol: &str, mode: QueryMode, depth: usize, min: f64) -> String {
    let answer = ask(g, symbol, mode, depth, min);
    let found = &answer.matches[0];
    let hop = |h: &Hop| format!("{}<{} ", label(g, h.node), label(g, h.via));
    let hops: String = found.hops.iter().map(hop).collect();
    format!("{hops}hidden {}", found.hidden)
}

#[test]
fn a_walk_up_goes_through_the_trait_of_a_method() {
    let g = graph(&[(
        "src/lib.rs",
        "trait Job {\n    fn exec(&self);\n}\nstruct X;\nimpl Job for X {\n    fn exec(&self) {\n        helper();\n    }\n}\n\
         fn helper() {}\nfn main_loop(j: &dyn Job) {\n    j.exec();\n}\nfn guess() {\n    let j = unknown();\n    j.exec();\n}\n",
    )]);
    let up = |symbol, mode, depth, min| reached(&g, symbol, mode, depth, min);
    assert_eq!(
        up("helper", QueryMode::Impact, 3, 0.8),
        "X::exec<helper main_loop<X::exec hidden 1"
    );
    assert_eq!(
        up("helper", QueryMode::Callers, 2, 0.6),
        "X::exec<helper main_loop<X::exec guess<X::exec hidden 0"
    );
    assert_eq!(up("X::exec", QueryMode::Callers, 1, 0.8), "hidden 1");
    assert_eq!(
        up("X::exec", QueryMode::Impact, 1, 0.6),
        "main_loop<X::exec guess<X::exec hidden 0"
    );
    let depth_one = ask(&g, "X::exec", QueryMode::Callers, 1, 0.6);
    assert_eq!(depth_one.matches[0].trait_callers, 2);
}

#[test]
fn a_default_method_of_an_unsure_type_is_counted() {
    let kind = |name: &str| {
        format!("pub trait {name} {{\n    fn go(&self) {{}}\n}}\npub struct C;\nimpl {name} for C {{}}\n")
    };
    let (p, q) = (kind("P"), kind("Q"));
    let g = graph(&[
        ("src/a.rs", &p),
        ("src/b.rs", &q),
        (
            "src/x.rs",
            "use crate::prelude::C;\nfn top(c: C) {\n    c.go();\n}\n",
        ),
    ]);
    for symbol in ["P::go", "Q::go"] {
        assert_eq!(reached(&g, symbol, QueryMode::Callers, 1, 0.6), "hidden 1");
    }
}

#[test]
fn lines_of_two_callers_are_not_merged() {
    let g = graph(&[(
        "src/lib.rs",
        "fn root() {}\nfn a() {\n    root();\n}\nfn b() {\n    root();\n}\nfn c() {\n    a();\n    b();\n}\n",
    )]);
    assert_eq!(
        reached(&g, "root", QueryMode::Callers, 2, 0.6),
        "a<root b<root c<a c<b hidden 0"
    );
}

#[test]
fn a_crowd_of_one_name_keeps_the_local_call() {
    let data: Vec<FileGraphData> = (0..300)
        .map(|i| {
            data(
                &format!("src/m{i:03}.rs"),
                "fn helper() {}\nfn t() {\n    helper();\n}\n",
            )
        })
        .collect();
    assert_eq!(SymbolGraph::from_files(data).edges().count(), 300);
}

#[test]
fn imports_modules_and_trait_walks_do_not_grow_quadratically() {
    let time = |n: usize| {
        let mut source = String::from("trait Job {\n    fn exec(&self);\n}\nfn helper() {}\n");
        for i in 0..n {
            source.push_str(&format!(
                "use a{i}::run;\nimpl Job for S{i} {{\nfn exec(&self) {{\nhelper();\nrun();\n}}\n}}\nmod m{i} {{\nfn local() {{}}\nfn t(j: &dyn Job) {{\nlocal();\nj.exec();\n}}\n}}\n"
            ));
        }
        let start = Instant::now();
        let g = graph(&[("src/lib.rs", &source)]);
        for min in [0.4, 0.6] {
            let up = ask(&g, "helper", QueryMode::Impact, 5, min);
            assert!(up.matches[0].hops.len() >= 2 * n);
        }
        start.elapsed().as_secs_f64()
    };
    let (small, big) = (time(2_000), time(8_000));
    assert!(big < small * 10.0 + 0.5, "{small} -> {big}");
}

/// Files, the symbol asked for, the confidence, and the callers with the hidden count.
type Case<'a> = (Files<'a>, &'a str, f64, &'a str);

fn check_callers(table: &[Case]) {
    for &(files, symbol, min, want) in table {
        let got = reached(&graph(files), symbol, QueryMode::Callers, 1, min);
        assert_eq!(got, want, "{symbol}: {files:?}");
    }
}

#[test]
fn calls_through_unclear_imports_and_types_are_counted() {
    const OS: &str = "pub struct Os;\nimpl Os {\n    pub fn open() -> Os { Os }\n}\n";
    check_callers(&[
        // An alias of a re-exported name that two functions have.
        (
            &[
                ("src/lib.rs", "mod a;\nmod b;\nmod c;\n"),
                ("src/a.rs", "pub use crate::c::inner::count;\n"),
                ("src/b.rs", "pub fn count() {}\n"),
                ("src/c/inner.rs", "pub fn count() {}\n"),
                ("src/u.rs", "use crate::a::count as ct;\nfn top() {\n    ct();\n}\n"),
            ],
            "inner::count",
            0.6,
            "hidden 1",
        ),
        // Two `use` of one type name, as with `cfg`.
        (
            &[
                ("src/lib.rs", "use unix::Os;\nuse win::Os;\nfn top() {\n    Os::open();\n}\n"),
                ("src/unix.rs", OS),
                ("src/win.rs", OS),
            ],
            "unix::Os::open",
            0.6,
            "hidden 1",
        ),
        // Two structs of one name in two inline modules, each with a field `x`.
        (
            &[(
                "src/lib.rs",
                "struct A;\nimpl A { fn go(&self) {} }\nstruct B;\nimpl B { fn go(&self) {} }\n\
                 mod p {\n    struct S { x: super::A }\n    fn f(s: &S) {\n        s.x.go();\n    }\n}\n\
                 mod q {\n    struct S { x: super::B }\n    fn f(s: &S) {\n        s.x.go();\n    }\n}\n",
            )],
            "A::go",
            0.6,
            "hidden 2",
        ),
        // A type declared inside a function has the name of a project type.
        (
            &[
                (
                    "src/lib.rs",
                    "mod g;\nfn t() {\n    struct Guard;\n    impl Guard { fn go(&self) {} }\n    let g = Guard;\n    g.go();\n}\n",
                ),
                ("src/g.rs", "pub struct Guard;\nimpl Guard {\n    pub fn go(&self) {}\n}\n"),
            ],
            "Guard::go",
            0.9,
            "hidden 1",
        ),
        // A private namesake of a re-exported external function is only a guess.
        (
            &[
                ("src/lib.rs", "mod a;\npub use ext::go;\nfn top() {\n    crate::go();\n}\n"),
                ("src/a.rs", "fn go() {}\n"),
            ],
            "a::go",
            0.9,
            "hidden 1",
        ),
    ]);
}

#[test]
fn receivers_that_may_be_another_type_keep_the_call() {
    check_callers(&[
        // An external wrapper that derefs to its argument.
        (
            &[(
                "src/lib.rs",
                "struct Foo;\nimpl Foo { fn go(&self) {} }\nstatic G: Lazy<Foo> = Lazy::new(|| Foo);\n\
                 fn top() {\n    G.go();\n}\nfn other(y: std::mem::ManuallyDrop<Foo>) {\n    y.go();\n}\n",
            )],
            "Foo::go",
            0.6,
            "top<Foo::go other<Foo::go hidden 0",
        ),
        // An associated type of a generic parameter.
        (
            &[(
                "src/lib.rs",
                "struct Se;\nimpl Se {\n    fn find<C: Col>(&self, c: &C) -> Result<C::Fruit, u8> { q() }\n}\n\
                 struct Cnt;\nimpl Cnt { fn get_it(&self) {} }\n\
                 fn top(s: Se) {\n    let c = s.find(&x()).unwrap();\n    c.get_it();\n}\n",
            )],
            "Cnt::get_it",
            0.6,
            "top<Cnt::get_it hidden 0",
        ),
        // `unwrap_err` does not give the success value.
        (
            &[(
                "src/lib.rs",
                "struct Er;\nimpl Er { fn code(&self) {} }\nstruct Va;\nimpl Va { fn code(&self) {} }\n\
                 fn v() -> Result<Va, Er> { x() }\nfn top() {\n    v().unwrap_err().code();\n}\n",
            )],
            "Er::code",
            0.6,
            "hidden 1",
        ),
        // A method of a project trait on a primitive, called by its path.
        (
            &[(
                "src/lib.rs",
                "trait Rd {\n    fn rd(&self);\n}\nimpl Rd for u32 { fn rd(&self) {} }\nfn top() {\n    u32::rd(&1);\n}\n",
            )],
            "Rd::rd",
            0.6,
            "top<Rd::rd hidden 0",
        ),
        // Of two types of a name, the one in this file gets it from a trait.
        (
            &[
                ("src/a.rs", "pub struct Config;\nimpl Config {\n    pub fn run(&self) {}\n}\n"),
                (
                    "src/b.rs",
                    "pub trait Rn {\n    fn run(&self);\n}\npub struct Config;\nimpl Rn for Config { fn run(&self) {} }\n\
                     fn top(c: Config) {\n    c.run();\n}\n",
                ),
            ],
            "b::Config::run",
            0.6,
            "top<Config::run hidden 0",
        ),
    ]);
}

#[test]
fn a_function_used_as_a_value_is_a_use() {
    let forms = [
        "let t = [alpha, other];",
        "let t = &[alpha];",
        "let t = vec![alpha];",
        "let t = { alpha };",
        "let t = if c { other } else { alpha };",
        "let g = &alpha;",
        "let x = alpha as fn();",
        "v.map(|_| alpha);",
    ];
    for form in forms {
        let source =
            format!("fn alpha() {{}}\nfn other() {{}}\nfn top(c: bool, v: V) {{\n    {form}\n}}\n");
        let g = graph(&[("src/lib.rs", &source)]);
        let got = reached(&g, "alpha", QueryMode::Callers, 1, 0.6);
        assert_eq!(got, "top<alpha hidden 0", "{form}");
    }
}

#[test]
fn operators_after_a_block_are_not_a_closure() {
    let g = graph(&[(
        "src/lib.rs",
        "fn a() -> u8 { 1 }\nfn leaf() -> u8 { 1 }\nfn top() {\n    let x = unsafe { a() } | leaf();\n}\n",
    )]);
    assert_eq!(edges(&g), ["top>a:0.98", "top>leaf:0.98"]);
}

#[test]
fn a_wrapper_does_not_call_itself() {
    let g = graph(&[(
        "src/lib.rs",
        "trait Prov {\n    fn comp(&self);\n}\nimpl Prov for Box<dyn Prov> {\n    fn comp(&self) {\n        (**self).comp()\n    }\n}\n",
    )]);
    assert_eq!(
        reached(&g, "Box::comp", QueryMode::Callers, 1, 0.4),
        "hidden 0"
    );
    assert_eq!(
        reached(&g, "Prov::comp", QueryMode::Callers, 1, 0.6),
        "Box::comp<Prov::comp hidden 0"
    );
}

#[test]
fn a_file_level_super_import_is_read_from_the_file() {
    let a = "use super::leaf;\nmod inner {\n    pub fn leaf() {}\n}\nmod tests {\n    use super::*;\n    fn t() {\n        leaf();\n    }\n}\n";
    check_callers(&[(
        &[
            ("src/lib.rs", "pub fn leaf() {}\nmod a;\n"),
            ("src/a.rs", a),
        ],
        "crate::leaf",
        0.6,
        "t<leaf hidden 0",
    )]);
}

#[test]
fn a_crowd_above_the_limit_gives_no_sure_edge() {
    let twin = "pub fn run() {}\n";
    let mut files = vec![data("src/lib.rs", "fn top() {\n    crate::run();\n}\n")];
    files.extend((0..300).map(|i| data(&format!("src/m{i:03}.rs"), twin)));
    let g = SymbolGraph::from_files(files);
    assert!(g.edges().all(|e| e.tier.confidence() < 0.9));
}

#[test]
fn traits_of_one_name_are_counted_once() {
    const VIS: &str = "pub trait Vis {\n    fn go(&self);\n}\n";
    let a = format!("{VIS}pub struct X;\nimpl Vis for X {{ fn go(&self) {{}} }}\n");
    let b = format!("{VIS}fn user(v: &dyn Vis) {{\n    v.go();\n}}\n");
    let g = graph(&[("src/a.rs", &a), ("src/b.rs", &b)]);
    for (min, hidden, through) in [(0.6, 1, 0), (0.4, 0, 1)] {
        let found = &ask(&g, "X::go", QueryMode::Callers, 1, min).matches[0];
        let seen = (found.hidden, found.trait_callers + found.hops.len());
        assert_eq!(seen, (hidden, through), "{min}");
    }
}

#[test]
fn an_implementation_that_calls_nothing_has_no_callees() {
    let g = graph(&[(
        "src/lib.rs",
        "trait Job {\n    fn exec(&self);\n}\nstruct X;\nimpl Job for X { fn exec(&self) {} }\n\
         fn top(j: &dyn Job) {\n    j.exec();\n}\n",
    )]);
    assert_eq!(
        reached(&g, "X::exec", QueryMode::Callees, 1, 0.6),
        "hidden 0"
    );
}

#[test]
fn names_of_patterns_globs_and_variants_keep_their_scope() {
    const CMD: &str = "pub enum Cmd { Run(u8) }\nimpl Cmd { pub fn go(&self) {} }\n";
    const RUN: &str = "pub struct Run;\nimpl Run { pub fn go(&self) {} }\n";
    const VARIANT: &str =
        "mod cmd;\nmod other;\nuse crate::cmd::Cmd::Run;\nfn top() {\n    Run(1).go();\n}\n";
    let variant = [
        ("src/lib.rs", VARIANT),
        ("src/cmd.rs", CMD),
        ("src/other.rs", RUN),
    ];
    check_callers(&[
        // The name of a condition ends with its block.
        (
            &[(
                "src/lib.rs",
                "fn leaf() {}\nfn top(a: Option<u8>) {\n    if let Some(leaf) = a && c() {}\n    leaf();\n}\n",
            )],
            "leaf",
            0.6,
            "top<leaf hidden 0",
        ),
        // A pattern after an arm that ends without a comma.
        (
            &[(
                "src/lib.rs",
                "fn path() {}\nfn top(e: E) {\n    match e {\n        E::A => unsafe { f() }\n        E::B(path) => drop(path),\n    }\n}\n",
            )],
            "path",
            0.6,
            "hidden 0",
        ),
        // The type may come from the glob of another crate.
        (
            &[
                ("src/lib.rs", "mod cli;\nuse ext::*;\nfn top() {\n    Command::new();\n}\n"),
                ("src/cli.rs", "pub struct Command;\nimpl Command { pub fn new() {} }\n"),
            ],
            "Command::new",
            0.6,
            "hidden 1",
        ),
        // But not when this file declares it.
        (
            &[
                (
                    "src/lib.rs",
                    "mod cli;\nuse ext::*;\npub struct Command;\nfn top() {\n    Command::new();\n}\n",
                ),
                ("src/cli.rs", "impl crate::Command { pub fn new() {} }\n"),
            ],
            "Command::new",
            0.9,
            "top<Command::new hidden 0",
        ),
        // An imported variant has the type of its enum.
        (&variant, "Cmd::go", 0.9, "top<Cmd::go hidden 0"),
        (&variant, "Run::go", 0.9, "hidden 0"),
    ]);
}

#[test]
fn methods_of_one_line_impls_are_found_and_called() {
    let source = "pub trait Shape { fn area(&self) -> f64; }\n\
                  pub struct Sq(pub f64);\n\
                  pub struct Ci(pub f64);\n\
                  impl Shape for Sq { fn area(&self) -> f64 { self.0 } }\n\
                  impl Shape for Ci {\n    fn area(&self) -> f64 { self.0 }\n}\n\
                  pub fn typed(s: &Sq) -> f64 { s.area() }\n\
                  impl Sq { fn a(&self) { self.b() } fn b(&self) {} } fn free() { b() } fn b() {}\n";
    let adapter = adapter_for_ext("rs").unwrap();
    // The source as written: `data` would move declarations to the start of a line.
    let file = file_data("src/lib.rs", source, "rs", adapter, None).unwrap();
    let g = SymbolGraph::from_files(vec![file]);
    for symbol in ["Sq::area", "Ci::area", "Shape::area"] {
        assert_eq!(ask(&g, symbol, QueryMode::Callers, 1, 0.6).total, 1);
    }
    assert_eq!(
        edges(&g),
        ["typed>Sq::area:0.98", "Sq::a>Sq::b:0.98", "free>b:0.98"]
    );
}
