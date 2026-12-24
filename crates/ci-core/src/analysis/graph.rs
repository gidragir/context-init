//! The symbol graph: declarations, the calls between them, and who reaches whom.

mod resolve;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::analysis::lang::adapter_for_ext;
use crate::analysis::pack::{is_safe_source, validate_file_patterns};
use crate::storage::L0Index;

/// A name brought into a file: `use a::b::name as alias;`. A glob has the name `*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawImport {
    /// The segments before the name.
    pub path: Vec<String>,
    pub name: String,
    pub alias: Option<String>,
    /// The first and last line of the block the `use` stands in; all lines at the top level.
    pub lines: (usize, usize),
}

/// How a symbol is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EdgeKind {
    Calls,
    /// A function used as a value.
    References,
}

/// One step from an expression to the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Field(String),
    Method(String),
    /// `?`, or the binding of `Some(x)` / `Ok(x)`.
    Unwrap,
    /// An element: `for x in ..`, `v[i]`, the parameter of a closure passed to a method.
    Elem,
}

/// Where the type of an expression comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Root {
    /// A type as written, without references, lifetimes, `mut`, `dyn`, `impl`: `Vec<Foo>`.
    Type(String),
    /// The value of a function call or a constant: `a::b::make`.
    Item(Vec<String>),
}

/// What is known about the type of an expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receiver {
    pub root: Root,
    pub steps: Vec<Step>,
}

/// How a reference names its target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefTarget {
    /// `name(..)` or `a::b::name(..)`; the segments before the name.
    Path(Vec<String>),
    /// `receiver.name(..)`; `None` when nothing is known about the receiver.
    Method(Option<Receiver>),
}

/// A use of a name that is not yet matched to a declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedRef {
    /// Index of the enclosing declaration in the spans of the file.
    pub from: usize,
    pub name: String,
    pub target: RefTarget,
    pub kind: EdgeKind,
    pub line: usize,
}

/// The declared type of a field, a constant, or a function result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeFact {
    /// The struct of a field.
    pub owner: Option<String>,
    /// The span of a function or constant.
    pub span: Option<usize>,
    pub name: String,
    pub ty: String,
    pub line: usize,
}

/// Everything the symbol graph takes from one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedReferences {
    pub imports: Vec<RawImport>,
    pub refs: Vec<UnresolvedRef>,
    pub types: Vec<TypeFact>,
}

/// Matches listed in one answer.
const MAX_MATCHES: usize = 20;
const MAX_DEPTH: usize = 5;

/// A declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolNode {
    pub name: String,
    /// The type or trait the declaration belongs to.
    pub owner: Option<String>,
    /// The trait of `impl Trait for Owner`.
    pub trait_name: Option<String>,
    /// The crate, then the modules.
    pub module: Vec<String>,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub line_end: usize,
    pub is_public: bool,
    pub is_test: bool,
}

/// What one file adds to the graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileGraphData {
    pub rel_path: String,
    /// The crate, then the modules.
    pub module: Vec<String>,
    pub nodes: Vec<SymbolNode>,
    /// Type and trait of each trait implementation.
    pub impls: Vec<(String, String)>,
    /// `from` and `span` are indexes into `nodes`.
    pub refs: ExtractedReferences,
}

/// How the target of an edge was found, from the weakest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResolutionTier {
    Ambiguous,
    UniqueGlobal,
    ReceiverType,
    ExplicitImport,
    SameFile,
}

impl ResolutionTier {
    /// How likely the edge is right, from 0 to 1.
    pub fn confidence(self) -> f64 {
        [0.40, 0.65, 0.90, 0.92, 0.98][self as usize]
    }
}

/// A use of the node `to` by the node `from`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphEdge {
    pub from: usize,
    /// A node; from the number of nodes on, the number of what an ambiguous name can mean.
    pub to: usize,
    pub kind: EdgeKind,
    pub line: usize,
    pub tier: ResolutionTier,
}

/// What an ambiguous reference can mean: the name, the type when known, and whether it is a
/// method.
type Meaning = (String, Option<String>, bool);

/// The number of a meaning, after those of the nodes; a new one when it has none.
fn number(numbers: &mut HashMap<Meaning, usize>, nodes: usize, meaning: Meaning) -> usize {
    let next = nodes + numbers.len();
    *numbers.entry(meaning).or_insert(next)
}

/// Indexes by key, each group in the order given.
fn grouped<K: Hash + Eq>(pairs: impl Iterator<Item = (K, usize)>) -> HashMap<K, Vec<usize>> {
    let mut out: HashMap<K, Vec<usize>> = HashMap::new();
    for (key, i) in pairs {
        out.entry(key).or_default().push(i);
    }
    out
}

/// The meanings that a declaration can be.
fn meanings(node: &SymbolNode) -> impl Iterator<Item = Meaning> + '_ {
    let method = node.owner.is_some();
    let any = method.then(|| (node.name.clone(), None, true));
    let own = (node.name.clone(), node.owner.clone(), method);
    std::iter::once(own).chain(any)
}

/// The direction of a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryMode {
    Callers,
    Callees,
    /// Callers of callers: what a change can reach.
    Impact,
}

/// What to look up.
#[derive(Debug, Clone)]
pub struct GraphQuery {
    /// `name`, `Type::name` or `module::Type::name`.
    pub symbol: String,
    /// A path suffix of the declaring file.
    pub file: Option<String>,
    pub mode: QueryMode,
    pub depth: usize,
    pub min_confidence: f64,
}

/// A node reached from a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    pub node: usize,
    /// The node it was reached from.
    pub via: usize,
    pub depth: usize,
    /// Call sites, in the file of the caller.
    pub lines: Vec<(usize, EdgeKind)>,
    /// The weakest of the call sites.
    pub tier: ResolutionTier,
}

/// One declaration that the symbol names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub node: usize,
    /// By depth, then node.
    pub hops: Vec<Hop>,
    /// References left out because of `min_confidence`.
    pub hidden: usize,
    /// Calls of the trait's own declaration, for a method of `impl Trait for Type`.
    pub trait_callers: usize,
}

/// The answer to a [`GraphQuery`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphAnswer {
    /// The first [`MAX_MATCHES`] matches by file and line.
    pub matches: Vec<Match>,
    /// The number of all matches.
    pub total: usize,
}

/// The declarations of a project and the calls between them.
#[derive(Debug, Default)]
pub struct SymbolGraph {
    nodes: Vec<SymbolNode>,
    edges: Vec<GraphEdge>,
    /// Edge indexes by target; the edges themselves are sorted by source.
    into: HashMap<usize, Vec<usize>>,
    numbers: HashMap<Meaning, usize>,
    /// Functions by the number of what an ambiguous reference to them says.
    meant: HashMap<usize, Vec<usize>>,
    named: HashMap<String, Vec<usize>>,
    subsystems: BTreeMap<String, String>,
    /// What the graph was built from.
    pub coverage: Coverage,
}

/// The files behind a graph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Files in the graph.
    pub files: usize,
    /// Source files of languages without a graph, per extension.
    pub unsupported: BTreeMap<String, usize>,
    /// Files that could not be read, per extension.
    pub unreadable: BTreeMap<String, usize>,
}

impl SymbolGraph {
    /// The graph of `files`, relative to `root`, read on all cores.
    pub fn build(root: &Path, files: &[String], index: Option<&L0Index>) -> Self {
        let mut unsupported = BTreeMap::new();
        let mut sources = Vec::new();
        for path in files {
            let ext = path.rsplit_once('.').map_or("", |p| p.1);
            let Some(adapter) = adapter_for_ext(ext) else {
                continue;
            };
            let graph = adapter.extract_references("", ext, &[]).is_some();
            if graph {
                sources.push((path.as_str(), ext, adapter));
            } else {
                *unsupported.entry(ext.to_string()).or_default() += 1;
            }
        }
        let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let manifest_text = |path: &str| {
            let safe = is_safe_source(root, &canonical_root, path);
            safe.then(|| std::fs::read_to_string(root.join(path)).ok())
                .flatten()
        };
        let mut packages: HashMap<&str, Option<String>> = HashMap::new();
        for &(path, ..) in &sources {
            if let Some(dir) = package_dir(path) {
                let read = || package_name(&manifest_text(&format!("{dir}Cargo.toml"))?);
                packages.entry(dir).or_insert_with(read);
            }
        }
        let read_one = |&(path, ext, adapter): &(&str, &str, _)| {
            let package = package_dir(path).and_then(|d| packages[d].as_deref());
            resolve::file_data(path, &manifest_text(path)?, ext, adapter, package)
        };
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
        // More parts than workers would not help: a part is small next to a thread.
        let chunk = sources.len().div_ceil(workers).max(1);
        let data: Vec<FileGraphData> = std::thread::scope(|scope| {
            let parts = sources.chunks(chunk).map(|part| {
                let read_one = &read_one;
                scope.spawn(move || part.iter().filter_map(read_one).collect::<Vec<_>>())
            });
            let parts: Vec<_> = parts.collect();
            let joined = parts.into_iter().map(|h| h.join().unwrap_or_default());
            joined.flatten().collect()
        });
        // What was wanted and is not there could not be read.
        let read: HashSet<&str> = data.iter().map(|f| f.rel_path.as_str()).collect();
        let mut unreadable = BTreeMap::new();
        for (_, ext, _) in sources.iter().filter(|s| !read.contains(s.0)) {
            *unreadable.entry(ext.to_string()).or_default() += 1;
        }
        let subsystems = index.iter().flat_map(|i| &i.subsystems);
        let mut graph = Self::from_files(data);
        graph.subsystems = subsystems
            .flat_map(|sub| {
                let listed = sub.files.iter().map(|f| &f.path).chain(&sub.key_files);
                listed.map(move |path| (path.clone(), sub.id.clone()))
            })
            .collect();
        graph.coverage.unsupported = unsupported;
        graph.coverage.unreadable = unreadable;
        graph
    }

    /// Resolves the references between `files`.
    pub fn from_files(mut files: Vec<FileGraphData>) -> Self {
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let nodes: Vec<SymbolNode> = files.iter().flat_map(|f| f.nodes.clone()).collect();
        let (edges, mut numbers) = resolve::resolve(&nodes, &files);
        let into = grouped(edges.iter().enumerate().map(|(i, e)| (e.to, i)));
        let mut meant: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, n) in nodes.iter().enumerate().filter(|n| n.1.kind == "fn") {
            for meaning in meanings(n) {
                let to = number(&mut numbers, nodes.len(), meaning);
                meant.entry(to).or_default().push(i);
            }
        }
        let named = grouped(nodes.iter().enumerate().map(|(i, n)| (n.name.clone(), i)));
        Self {
            nodes,
            edges,
            into,
            numbers,
            meant,
            named,
            subsystems: BTreeMap::new(),
            coverage: Coverage {
                files: files.len(),
                ..Coverage::default()
            },
        }
    }

    /// Declarations by file and line.
    pub fn nodes(&self) -> &[SymbolNode] {
        &self.nodes
    }

    /// Resolved uses by source, line and target.
    pub fn edges(&self) -> impl Iterator<Item = &GraphEdge> {
        self.edges.iter().filter(|e| e.to < self.nodes.len())
    }

    /// The subsystem that lists `file`.
    pub fn subsystem_of(&self, file: &str) -> Option<&str> {
        self.subsystems.get(file).map(String::as_str)
    }

    fn calls_from(&self, node: usize) -> impl Iterator<Item = &GraphEdge> {
        let start = self.edges.partition_point(|e| e.from < node);
        self.edges[start..]
            .iter()
            .take_while(move |e| e.from == node)
    }

    fn calls_to(&self, node: usize) -> impl Iterator<Item = &GraphEdge> {
        let all = self.into.get(&node).into_iter().flatten();
        all.map(|&i| &self.edges[i])
    }

    /// Calls between subsystems: (caller, callee) -> their number.
    pub fn subsystem_edges(&self, min_confidence: f64) -> BTreeMap<(String, String), usize> {
        let mut out = BTreeMap::new();
        for e in self.edges() {
            let of = |node: usize| self.subsystem_of(&self.nodes[node].file);
            match (of(e.from), of(e.to)) {
                (Some(a), Some(b)) if a != b && e.tier.confidence() >= min_confidence => {
                    *out.entry((a.to_string(), b.to_string())).or_default() += 1;
                }
                _ => {}
            }
        }
        out
    }

    /// Who calls, or is called by, the declarations that the query names.
    pub fn query(&self, query: &GraphQuery) -> Result<GraphAnswer> {
        if let Some(file) = &query.file {
            validate_file_patterns(std::slice::from_ref(file))?;
        }
        let symbol = query
            .symbol
            .trim()
            .trim_end_matches("()")
            .replace('.', "::");
        let parts: Vec<&str> = symbol.split("::").filter(|p| !p.is_empty()).collect();
        let named = parts.last().and_then(|name| self.named.get(*name));
        let matches: Vec<usize> = named
            .into_iter()
            .flatten()
            .copied()
            .filter(|&i| {
                let n = &self.nodes[i];
                let full = n.module.iter().chain(&n.owner).chain([&n.name]).rev();
                let asked = parts.iter().rev();
                let fits =
                    asked.len() <= full.clone().count() && asked.zip(full).all(|(a, b)| a == b);
                fits && query.file.as_deref().is_none_or(|wanted| {
                    let head = n.file.strip_suffix(wanted.trim());
                    head.is_some_and(|h| h.is_empty() || h.ends_with('/'))
                })
            })
            .collect();
        Ok(GraphAnswer {
            total: matches.len(),
            matches: matches
                .into_iter()
                .take(MAX_MATCHES)
                .map(|node| self.walk(node, query))
                .collect(),
        })
    }

    /// The declarations in the trait of the method that `node` implements.
    fn declarations(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        let n = &self.nodes[node];
        let meaning = n
            .trait_name
            .as_deref()
            .map(|t| (n.name.clone(), Some(t.to_string()), true));
        let all = meaning.and_then(|m| self.meant.get(self.numbers.get(&m)?));
        let all = all.into_iter().flatten().copied();
        all.filter(|&i| self.nodes[i].trait_name.is_none())
    }

    /// Breadth-first search from `root`; a visited node is not expanded again.
    fn walk(&self, root: usize, query: &GraphQuery) -> Match {
        let callers = query.mode != QueryMode::Callees;
        let trusted = |tier: ResolutionTier| tier.confidence() >= query.min_confidence;
        // Past one step of callers, the callers of a trait's declaration count too.
        let through = callers && (query.mode == QueryMode::Impact || query.depth > 1);
        let (mut hops, mut hidden) = (Vec::new(), 0);
        let mut frontier = vec![root];
        // Reported nodes; the root is one only when recursion leads back to it.
        let mut seen = HashSet::new();
        // Callers and meanings are read once a query, however many nodes share them.
        let mut done = HashSet::new();
        for depth in 1..=query.depth.clamp(1, MAX_DEPTH) {
            let mut level: BTreeMap<(usize, usize), Hop> = BTreeMap::new();
            let mut reach = |node: usize, via: usize, line, kind: EdgeKind, tier| {
                if seen.contains(&node) {
                    return;
                }
                let hop = level.entry((node, via)).or_insert(Hop {
                    node,
                    via,
                    depth,
                    lines: Vec::new(),
                    tier,
                });
                hop.lines.push((line, kind));
                hop.tier = hop.tier.min(tier);
            };
            for &at in &frontier {
                if !callers {
                    for e in self.calls_from(at) {
                        if !trusted(e.tier) {
                            hidden += 1;
                        } else if e.to < self.nodes.len() {
                            reach(e.to, at, e.line, e.kind, e.tier);
                        } else if done.insert(e.to) {
                            for &to in self.meant.get(&e.to).into_iter().flatten() {
                                reach(to, at, e.line, e.kind, e.tier);
                            }
                        }
                    }
                    continue;
                }
                let declared = self.declarations(at).filter(|_| through);
                for node in std::iter::once(at).chain(declared) {
                    let all = meanings(&self.nodes[node]);
                    let all = all.filter_map(|m| self.numbers.get(&m).copied());
                    for to in std::iter::once(node).chain(all) {
                        if !done.insert(to) {
                            continue;
                        }
                        for e in self.calls_to(to) {
                            match trusted(e.tier) {
                                true => reach(e.from, at, e.line, e.kind, e.tier),
                                false => hidden += 1,
                            }
                        }
                    }
                }
            }
            frontier.clear();
            for ((node, _), mut hop) in level {
                hop.lines.sort_by_key(|l| l.0);
                hop.lines.dedup();
                if seen.insert(node) && node != root {
                    frontier.push(node);
                }
                hops.push(hop);
            }
        }
        // Not walked through, the calls of the trait's declaration are only counted.
        let mut trait_callers = 0;
        for declared in self.declarations(root).filter(|_| !through) {
            let first = meanings(&self.nodes[declared]).next();
            let first = first.and_then(|m| self.numbers.get(&m).copied());
            let targets = std::iter::once(declared).chain(first);
            for e in targets.flat_map(|to| self.calls_to(to)) {
                match trusted(e.tier) {
                    true => trait_callers += 1,
                    false => hidden += usize::from(callers),
                }
            }
        }
        Match {
            node: root,
            hops,
            hidden,
            trait_callers,
        }
    }
}

/// The directory, with its slash, whose manifest names the crate of `path`.
fn package_dir(path: &str) -> Option<&str> {
    let mut at = 0;
    for part in path.split('/') {
        if matches!(part, "src" | "tests" | "benches" | "examples") {
            return Some(&path[..at]);
        }
        at += part.len() + 1;
    }
    None
}

/// The crate name that a manifest declares.
fn package_name(manifest: &str) -> Option<String> {
    let manifest: toml::Table = toml::from_str(manifest).ok()?;
    let name = |table| manifest.get(table)?.get("name")?.as_str();
    Some(name("lib").or_else(|| name("package"))?.replace('-', "_"))
}

#[cfg(test)]
mod tests;
