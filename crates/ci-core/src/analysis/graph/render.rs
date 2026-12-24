//! The text of a graph answer, the same for every front end.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// The answer as compact text, grouped by file.
pub fn render(graph: &SymbolGraph, query: &GraphQuery, answer: &GraphAnswer) -> String {
    let file = query.file.as_deref().unwrap_or_default();
    let ext = Path::new(file.trim()).extension().and_then(|e| e.to_str());
    if let Some(ext) = ext.filter(|e| !e.eq_ignore_ascii_case("rs")) {
        return format!("the graph is not built for .{ext} files; use rg\n");
    }
    let symbol = query.symbol.trim().trim_end_matches("()");
    let name = symbol.rsplit([':', '.']).next().unwrap_or(symbol);
    let mut out = String::new();
    if answer.total == 0 {
        if let Some(places) = graph.named.get(name) {
            out += &format!("no declaration matches `{symbol}` here; `{name}` is at:\n");
            let five = places.iter().take(5).copied();
            list(graph, five, places.len(), &mut out);
        } else {
            let files = count(graph.coverage.files, "Rust file");
            out += &format!("no function or type `{symbol}` in {files}\n");
        }
        let other = graph.coverage.unsupported.iter();
        let other: Vec<String> = other.map(|(ext, n)| format!("{n} .{ext}")).collect();
        if !other.is_empty() {
            let other = other.join(", ");
            out += &format!("the graph covers Rust only; not covered: {other}: use rg\n");
        }
    } else if answer.total > 3 {
        out += &format!("{} declarations of `{name}`\n", answer.total);
        let found = answer.matches.iter().map(|m| m.node);
        list(graph, found, answer.total, &mut out);
        out += &format!("narrow with Type::{name} or --file <path>\n");
    } else {
        for (i, m) in answer.matches.iter().enumerate() {
            out += if i > 0 { "\n" } else { "" };
            section(graph, query, m, &mut out);
        }
    }
    let unreadable = graph.coverage.unreadable;
    if unreadable > 0 {
        out += &format!("{} could not be read\n", count(unreadable, "file"));
    }
    out
}

fn label(n: &SymbolNode) -> String {
    let parts = n.owner.iter().chain([&n.name]);
    parts.cloned().collect::<Vec<_>>().join("::")
}

fn count(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// The places of `nodes`, the first of `total` declarations.
fn list(g: &SymbolGraph, nodes: impl Iterator<Item = usize>, total: usize, out: &mut String) {
    let mut rest = total;
    for i in nodes {
        let n = &g.nodes[i];
        *out += &format!("  {}:{} {}\n", n.file, n.line, label(n));
        rest -= 1;
    }
    if rest > 0 {
        *out += &format!("  and {rest} more\n");
    }
}

fn mark(tier: ResolutionTier, weak: &mut bool) -> String {
    let low = tier.confidence() < 0.90;
    *weak |= low;
    let mark = low.then(|| format!(" ~{:.2}", tier.confidence()));
    mark.unwrap_or_default()
}

fn joined<'a>(lines: impl IntoIterator<Item = &'a usize>) -> String {
    lines
        .into_iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn section(graph: &SymbolGraph, query: &GraphQuery, m: &Match, out: &mut String) {
    let root = &graph.nodes[m.node];
    let (name, kind) = (label(root), &root.kind);
    *out += &format!("{name} ({kind}, {}:{})\n", root.file, root.line);
    if root.kind != "fn" {
        *out += "the graph links functions\n";
        let methods = graph.nodes.iter().enumerate().filter(|(_, n)| {
            let owned = n.owner.as_ref() == Some(&root.name);
            n.kind == "fn" && owned && n.module.first() == root.module.first()
        });
        let methods: Vec<usize> = methods.map(|m| m.0).collect();
        let first = methods.iter().take(MAX_MATCHES).copied();
        list(graph, first, methods.len(), out);
        *out += &format!("uses of the {kind}: rg -nw {}\n", root.name);
        return;
    }
    let callees = query.mode == QueryMode::Callees;
    let impact = query.mode == QueryMode::Impact;
    // Test callers are only placed; test callees are functions like any.
    let in_test = |hop: &&Hop| graph.nodes[hop.node].is_test && !callees;
    let (tests, shown): (Vec<&Hop>, Vec<&Hop>) = m.hops.iter().partition(in_test);
    // Past one step the header of callers and callees still counts the direct ones only.
    let counted = |h: &Hop| impact || h.depth == 1;
    let prefix = ["", "direct "][usize::from(!impact && m.hops.iter().any(|h| h.depth > 1))];
    let mut places: BTreeMap<&str, (BTreeSet<usize>, ResolutionTier)> = BTreeMap::new();
    let mut tested = BTreeSet::new();
    for hop in &tests {
        let file = &graph.nodes[hop.node].file;
        if counted(hop) {
            tested.extend(hop.lines.iter().map(|&l| (file, l)));
        }
        let place = places.entry(file);
        let place = place.or_insert((BTreeSet::new(), hop.tier));
        place.0.extend(&hop.lines);
        place.1 = place.1.min(hop.tier);
    }
    let direct = shown.iter().filter(|h| counted(h));
    let calls = direct.clone().map(|h| h.lines.len()).sum::<usize>();
    let reached = direct.map(|h| h.node).collect::<BTreeSet<_>>();
    let functions = count(reached.len(), "function");
    let what = if callees { "callees" } else { "callers" };
    if m.hops.is_empty() && (m.hidden > 0 || m.trait_callers > 0) {
        *out += &format!("no certain {what}\n");
    } else if m.hops.is_empty() {
        let files = count(graph.coverage.files, "Rust file");
        *out += &format!("no {what} found in {files}\n");
    } else {
        if impact {
            let depth = query.depth.clamp(1, MAX_DEPTH);
            *out += &format!("impact (depth {depth}): {functions}");
        } else if reached.is_empty() {
            *out += &format!("{prefix}{what}: none outside tests");
        } else {
            *out += &format!("{prefix}{what}: {functions}, {}", count(calls, "call"));
        }
        if !tested.is_empty() {
            let more = if reached.is_empty() { "" } else { "more " };
            *out += &format!("; tests: {}", count(tested.len(), &format!("{more}call")));
        }
        out.push('\n');
    }
    let mut by = BTreeMap::<&str, usize>::new();
    let files = reached.iter().map(|&i| &graph.nodes[i].file);
    for subsystem in files.filter_map(|f| graph.subsystem_of(f)) {
        *by.entry(subsystem).or_default() += 1;
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by_key(|s| std::cmp::Reverse(s.1));
    if impact && !by.is_empty() {
        let by: Vec<String> = by.iter().map(|(s, n)| format!("{s} {n}")).collect();
        *out += &format!("subsystems: {}\n", by.join(", "));
    }
    let mut weak = false;
    let (mut at_depth, mut at_file) = (1, "");
    for hop in shown {
        let n = &graph.nodes[hop.node];
        if hop.depth != at_depth {
            *out += &format!("depth {}\n", hop.depth);
            (at_depth, at_file) = (hop.depth, "");
        }
        if n.file != at_file {
            at_file = &n.file;
            *out += &format!("{at_file}\n");
        }
        let lines = joined(&hop.lines);
        *out += &match callees {
            true => format!("  {} {} ({lines})", label(n), n.line),
            false => format!("  {} {lines}", label(n)),
        };
        *out += &mark(hop.tier, &mut weak);
        if hop.depth > 1 {
            let via = &graph.nodes[hop.via];
            let test = ["", " (in tests)"][usize::from(via.is_test && !callees)];
            *out += &format!(" -> {}{test}", label(via));
        }
        out.push('\n');
    }
    if !places.is_empty() {
        *out += ["tests\n", "tests, all depths\n"][usize::from(!tests.iter().all(|h| counted(h)))];
        for (file, (lines, tier)) in places {
            let lines = joined(&lines);
            *out += &format!("  {file} {lines}{}\n", mark(tier, &mut weak));
        }
    }
    if weak {
        *out += "~ marks the confidence of a match by name, not by type or import\n";
    }
    if m.hidden > 0 {
        let hidden = count(m.hidden, "uncertain use");
        *out += &format!("hidden: {hidden}, e.g. on a receiver of unknown type; --min-confidence 0.4 shows them\n");
    }
    if callees {
        return;
    }
    let declared = graph.declarations(m.node).next();
    if let Some(declared) = declared.filter(|_| m.trait_callers > 0) {
        let calls = count(m.trait_callers, "call");
        let declared = label(&graph.nodes[declared]);
        *out += &format!("also called through the trait: {calls}, see graph {declared}\n");
    } else if let Some(t) = root.trait_name.as_ref().filter(|_| m.hops.is_empty()) {
        *out += &format!("implements `{t}`: calls through the trait may not be seen\n");
    }
    if m.hops.is_empty() && root.is_public {
        *out += "public: code outside this repository may call it\n";
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(files: &[(&str, &str)]) -> SymbolGraph {
        let adapter = adapter_for_ext("rs").unwrap();
        let data = files
            .iter()
            .map(|(p, s)| resolve::file_data(p, s, "rs", adapter, None).unwrap())
            .collect();
        let listed = |p: &&str| (p.to_string(), p.split('/').next().unwrap().to_string());
        let mut graph = SymbolGraph::from_files(data);
        graph.subsystems = files.iter().map(|f| listed(&f.0)).collect();
        graph
    }

    fn ask(g: &SymbolGraph, symbol: &str, mode: QueryMode) -> String {
        ask_file(g, symbol, mode, None)
    }

    fn ask_file(g: &SymbolGraph, symbol: &str, mode: QueryMode, file: Option<&str>) -> String {
        let query = GraphQuery {
            symbol: symbol.into(),
            file: file.map(Into::into),
            mode,
            depth: if mode == QueryMode::Impact { 2 } else { 1 },
            min_confidence: 0.6,
        };
        render(g, &query, &g.query(&query).unwrap())
    }

    const LIB: &str = "pub fn leaf() {}\n\
fn mid() {\n    leaf();\n    leaf();\n}\n\
fn top() {\n    mid();\n    let f = leaf;\n}\n\
#[cfg(test)]\nmod tests {\n    fn check() {\n        super::leaf();\n    }\n}\n";

    #[test]
    fn callers_group_by_file_and_collapse_tests() {
        let g = graph(&[("a/src/lib.rs", LIB)]);
        assert_eq!(
            ask(&g, "leaf", QueryMode::Callers),
            "leaf (fn, a/src/lib.rs:1)\n\
             callers: 2 functions, 3 calls; tests: 1 more call\n\
             a/src/lib.rs\n  mid 3,4\n  top 8\n\
             tests\n  a/src/lib.rs 13\n"
        );
    }

    #[test]
    fn callees_and_impact() {
        let g = graph(&[("a/src/lib.rs", LIB)]);
        assert_eq!(
            ask(&g, "mid", QueryMode::Callees),
            "mid (fn, a/src/lib.rs:2)\ncallees: 1 function, 2 calls\n\
             a/src/lib.rs\n  leaf 1 (3,4)\n"
        );
        let impact = ask(&g, "leaf", QueryMode::Impact);
        assert!(
            impact.contains("impact (depth 2): 2 functions; tests: 1 more call\n"),
            "{impact}"
        );
        assert!(
            impact.contains("\na/src/lib.rs\n  mid 3,4\n  top 8\n"),
            "{impact}"
        );
    }

    #[test]
    fn honest_endings() {
        let g = graph(&[(
            "a/src/lib.rs",
            "pub struct S;\nimpl S {\n    pub fn save(&self) {}\n}\nfn go(x: X) {\n    x.save();\n}\n\
             struct T;\nimpl T {\n    fn save(&self) {}\n}\n",
        )]);
        let hidden = ask(&g, "S::save", QueryMode::Callers);
        assert!(hidden.contains("no certain callers\n"), "{hidden}");
        assert!(hidden.contains("hidden: 1 uncertain use, e.g. on a receiver of unknown type; --min-confidence 0.4 shows them\n"), "{hidden}");
        assert!(hidden.contains("public: code outside"), "{hidden}");
        let none = ask(&g, "go", QueryMode::Callers);
        assert!(none.contains("no callers found in 1 Rust file\n"), "{none}");
        let ty = ask(&g, "S", QueryMode::Callers);
        assert!(ty.contains("the graph links functions"), "{ty}");
        assert!(ty.contains("a/src/lib.rs:3 S::save\n"), "{ty}");
        assert!(ty.contains("rg -nw S\n"), "{ty}");
        assert_eq!(
            ask(&g, "nope", QueryMode::Callers),
            "no function or type `nope` in 1 Rust file\n"
        );
        let near = ask(&g, "Z::save", QueryMode::Callers);
        assert!(near.contains("a/src/lib.rs:3 S::save\n"), "{near}");
        assert_eq!(
            ask_file(&g, "go", QueryMode::Callers, Some("x.ts")),
            "the graph is not built for .ts files; use rg\n"
        );
    }

    #[test]
    fn trait_calls_are_mentioned() {
        let g = graph(&[(
            "a/src/lib.rs",
            "trait Run {\n    fn run(&self);\n}\nstruct S;\nimpl Run for S {\n    fn run(&self) {}\n}\n\
             fn go(r: &dyn Run) {\n    r.run();\n}\n",
        )]);
        let text = ask(&g, "S::run", QueryMode::Callers);
        assert!(
            text.contains("also called through the trait: 1 call, see graph Run::run\n"),
            "{text}"
        );
    }

    #[test]
    fn a_long_list_says_what_is_left_out() {
        let source: String = (0..7)
            .map(|i| format!("mod m{i} {{\n    fn run() {{}}\n}}\n"))
            .collect();
        let g = graph(&[("a/src/lib.rs", &source)]);
        let text = ask(&g, "Z::run", QueryMode::Callers);
        assert!(text.ends_with("run\n  and 2 more\n"), "{text}");
    }

    #[test]
    fn impact_names_the_subsystems_it_reaches() {
        let files = [
            (
                "a/src/lib.rs",
                "pub fn leaf() {}\nfn near() {\n    leaf();\n}\n",
            ),
            (
                "b/src/lib.rs",
                "fn one() {\n    a::leaf();\n}\nfn two() {\n    a::leaf();\n}\n",
            ),
        ];
        let text = ask(&graph(&files), "leaf", QueryMode::Impact);
        assert!(
            text.contains("impact (depth 2): 3 functions\nsubsystems: b 2, a 1\n"),
            "{text}"
        );
        let adapter = adapter_for_ext("rs").unwrap();
        let data = files
            .iter()
            .map(|(p, s)| resolve::file_data(p, s, "rs", adapter, None).unwrap())
            .collect();
        let without = SymbolGraph::from_files(data);
        let text = ask(&without, "leaf", QueryMode::Impact);
        assert!(!text.contains("subsystems"), "{text}");
    }

    #[test]
    fn deeper_callers_behind_tests_do_not_contradict_the_header() {
        let source = "pub fn leaf() {}\n#[cfg(test)]\nmod tests {\n    pub fn check() {\n        \
                      super::leaf();\n        super::leaf();\n    }\n}\nfn runner() {\n    tests::check();\n}\n";
        let g = graph(&[("a/src/lib.rs", source)]);
        let query = GraphQuery {
            symbol: "leaf".into(),
            file: None,
            mode: QueryMode::Callers,
            depth: 2,
            min_confidence: 0.6,
        };
        assert_eq!(
            render(&g, &query, &g.query(&query).unwrap()),
            "leaf (fn, a/src/lib.rs:1)\n\
             direct callers: none outside tests; tests: 2 calls\n\
             depth 2\na/src/lib.rs\n  runner 10 -> check (in tests)\n\
             tests\n  a/src/lib.rs 5,6\n"
        );
        let source =
            "pub fn leaf() {}\nfn mid() {\n    leaf();\n}\n#[cfg(test)]\nmod tests {\n    \
                      fn check() {\n        super::mid();\n    }\n}\n";
        let g = graph(&[("a/src/lib.rs", source)]);
        let text = render(&g, &query, &g.query(&query).unwrap());
        assert!(
            text.ends_with("tests, all depths\n  a/src/lib.rs 8\n"),
            "{text}"
        );
    }

    #[test]
    fn a_cut_list_of_declarations_says_how_many_are_left_out() {
        let source: String = (0..23)
            .map(|i| format!("mod m{i} {{\n    fn new() {{}}\n}}\n"))
            .collect();
        let g = graph(&[("a/src/lib.rs", &source)]);
        let text = ask(&g, "new", QueryMode::Callers);
        assert!(
            text.ends_with("new\n  and 3 more\nnarrow with Type::new or --file <path>\n"),
            "{text}"
        );
    }

    #[test]
    fn many_declarations_are_listed() {
        let source = "mod a {\n    fn new() {}\n}\nmod b {\n    fn new() {}\n}\nmod c {\n    fn new() {}\n}\n\
                      mod d {\n    pub fn new() {}\n}\nfn go() {\n    d::new();\n}\n";
        let g = graph(&[("a/src/lib.rs", source)]);
        let text = ask(&g, "new", QueryMode::Callers);
        assert!(
            text.starts_with("4 declarations of `new`\n  a/src/lib.rs:2 new\n"),
            "{text}"
        );
        assert!(text.ends_with("new\nnarrow with Type::new or --file <path>\n"));
    }
}
