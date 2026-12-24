//! The text of a graph answer, the same for every front end.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// The answer as compact text, grouped by file.
pub fn render(graph: &SymbolGraph, query: &GraphQuery, answer: &GraphAnswer) -> String {
    let ext = query
        .file
        .as_deref()
        .and_then(|f| Path::new(f.trim()).extension()?.to_str());
    let has_graph = |ext| adapter_for_ext(ext).and_then(|a| a.extract_references("", ext, &[]));
    if let Some(ext) = ext.filter(|e| has_graph(e).is_none()) {
        return format!("the graph is not built for .{ext} files; use rg\n");
    }
    let symbol = query.symbol.trim().trim_end_matches("()");
    let name = symbol.rsplit([':', '.']).next().unwrap_or(symbol);
    let mut out = String::new();
    if answer.total == 0 {
        if let Some(places) = graph.named.get(name) {
            out += &format!("no declaration matches `{symbol}` here; `{name}` is at:\n");
            list(graph, places.iter().copied(), 5, &mut out);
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
        list(graph, found, MAX_MATCHES, &mut out);
        out +=
            &format!("at most {MAX_MATCHES} listed; narrow with Type::{name} or --file <path>\n");
    } else {
        for (i, m) in answer.matches.iter().enumerate() {
            out += if i > 0 { "\n" } else { "" };
            section(graph, query, m, &mut out);
        }
    }
    let unreadable: usize = graph.coverage.unreadable.values().sum();
    if unreadable > 0 {
        out += &format!("{} could not be read\n", count(unreadable, "file"));
    }
    out
}

fn label(n: &SymbolNode) -> String {
    match &n.owner {
        Some(owner) => format!("{owner}::{}", n.name),
        None => n.name.clone(),
    }
}

fn count(n: usize, word: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {word}{s}")
}

fn list(g: &SymbolGraph, mut nodes: impl Iterator<Item = usize>, most: usize, out: &mut String) {
    for i in nodes.by_ref().take(most) {
        let n = &g.nodes[i];
        *out += &format!("  {}:{} {}\n", n.file, n.line, label(n));
    }
    let rest = nodes.count();
    if rest > 0 {
        *out += &format!("  and {rest} more\n");
    }
}

fn mark(tier: ResolutionTier, weak: &mut bool) -> String {
    if tier.confidence() >= 0.90 {
        return String::new();
    }
    *weak = true;
    format!(" ~{:.2}", tier.confidence())
}

fn joined(lines: impl Iterator<Item = usize>) -> String {
    let lines: Vec<String> = lines.map(|l| l.to_string()).collect();
    lines.join(",")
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
        list(graph, methods.map(|(i, _)| i), MAX_MATCHES, out);
        *out += &format!("uses of the {kind}: rg -nw {}\n", root.name);
        return;
    }
    let callees = query.mode == QueryMode::Callees;
    let impact = query.mode == QueryMode::Impact;
    // Test callers are only placed; test callees are functions like any.
    let in_test = |hop: &&Hop| graph.nodes[hop.node].is_test && !callees;
    let (tests, shown): (Vec<&Hop>, Vec<&Hop>) = m.hops.iter().partition(in_test);
    let mut places: BTreeMap<&str, (BTreeSet<usize>, ResolutionTier)> = BTreeMap::new();
    for hop in &tests {
        let place = places.entry(&graph.nodes[hop.node].file);
        let place = place.or_insert((BTreeSet::new(), hop.tier));
        place.0.extend(hop.lines.iter().map(|l| l.0));
        place.1 = place.1.min(hop.tier);
    }
    let tested: usize = places.values().map(|p| p.0.len()).sum();
    let direct = shown.iter().filter(|h| impact || h.depth == 1);
    let calls = direct.clone().map(|h| h.lines.len()).sum::<usize>();
    let functions = direct.map(|h| h.node).collect::<BTreeSet<_>>().len();
    let functions = count(functions, "function");
    let what = if callees { "callees" } else { "callers" };
    if m.hops.is_empty() {
        if m.hidden > 0 || m.trait_callers > 0 {
            *out += &format!("no certain {what}\n");
        } else {
            let files = count(graph.coverage.files, "Rust file");
            *out += &format!("no {what} found in {files}\n");
        }
    } else {
        if impact {
            let depth = query.depth.clamp(1, MAX_DEPTH);
            *out += &format!("impact (depth {depth}): {functions}");
        } else if shown.is_empty() {
            *out += "callers: none outside tests";
        } else {
            *out += &format!("{what}: {functions}, {}", count(calls, "call"));
        }
        if tested > 0 {
            let more = if shown.is_empty() { "" } else { "more " };
            *out += &format!("; tests: {}", count(tested, &format!("{more}call")));
        }
        out.push('\n');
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
        let lines = joined(hop.lines.iter().map(|l| l.0));
        *out += &match callees {
            true => format!("  {} {} ({lines})", label(n), n.line),
            false => format!("  {} {lines}", label(n)),
        };
        *out += &mark(hop.tier, &mut weak);
        if hop.depth > 1 {
            *out += &format!(" -> {}", label(&graph.nodes[hop.via]));
        }
        out.push('\n');
    }
    if !places.is_empty() {
        *out += "tests\n";
        for (file, (lines, tier)) in places {
            let lines = joined(lines.into_iter());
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
        SymbolGraph::from_files(data, |p| p.split('/').next().map(str::to_string))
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
    fn many_declarations_are_listed() {
        let source = "mod a {\n    fn new() {}\n}\nmod b {\n    fn new() {}\n}\nmod c {\n    fn new() {}\n}\n\
                      mod d {\n    pub fn new() {}\n}\nfn go() {\n    d::new();\n}\n";
        let g = graph(&[("a/src/lib.rs", source)]);
        let text = ask(&g, "new", QueryMode::Callers);
        assert!(
            text.starts_with("4 declarations of `new`\n  a/src/lib.rs:2 new\n"),
            "{text}"
        );
        assert!(text.ends_with("narrow with Type::new or --file <path>\n"));
    }
}
