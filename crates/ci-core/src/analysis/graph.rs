//! The symbol graph: declarations, the calls between them, and who reaches whom.

mod resolve;

use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// The inline modules around it.
    pub inline: Vec<String>,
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
/// Call sites kept for a target that is followed despite being ambiguous.
const MAX_GUESSED_LINES: usize = 8;

/// A declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolNode {
    pub name: String,
    /// The type or trait the declaration belongs to.
    pub owner: Option<String>,
    /// The trait, with its arguments, of `impl Trait for Owner`.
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
    SameSubsystem,
    ReceiverType,
    ExplicitImport,
    SameFile,
}

impl ResolutionTier {
    /// How likely the edge is right, from 0 to 1.
    pub fn confidence(self) -> f64 {
        [0.40, 0.65, 0.75, 0.90, 0.92, 0.98][self as usize]
    }
}

/// A use of the node `to` by the node `from`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
    pub kind: EdgeKind,
    pub line: usize,
    pub tier: ResolutionTier,
}

/// A use of a name that several declarations can be meant by.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AmbiguousRef {
    name: String,
    from: usize,
    line: usize,
    kind: EdgeKind,
    /// The type whose method is meant, when known.
    owner: Option<String>,
    /// `receiver.name(..)`.
    method: bool,
}

impl AmbiguousRef {
    fn can_mean(&self, node: &SymbolNode) -> bool {
        let owned = |owner| node.owner.as_ref() == Some(owner);
        let shape = self.method == node.owner.is_some();
        node.kind == "fn" && self.owner.as_ref().map_or(shape, owned)
    }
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
    into: Vec<Vec<usize>>,
    /// Ambiguous references by source, and their indexes by name.
    ambiguous: Vec<AmbiguousRef>,
    guessed: HashMap<String, Vec<usize>>,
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
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
        // More parts than workers would not help: a part is small next to a thread.
        let chunk = sources.len().div_ceil(workers).max(1);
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
        let read: Vec<(&str, Option<FileGraphData>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = sources
                .chunks(chunk)
                .map(|part| {
                    let (canonical_root, packages) = (&canonical_root, &packages);
                    scope.spawn(move || {
                        let data = part.iter().map(|&(path, ext, adapter)| {
                            let data = is_safe_source(root, canonical_root, path)
                                .then(|| std::fs::read_to_string(root.join(path)).ok())
                                .flatten()
                                .and_then(|s| {
                                    let package =
                                        package_dir(path).and_then(|d| packages[d].as_deref());
                                    resolve::file_data(path, &s, ext, adapter, package)
                                });
                            (ext, data)
                        });
                        data.collect::<Vec<_>>()
                    })
                })
                .collect();
            let parts = handles.into_iter();
            parts.flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        let mut unreadable = BTreeMap::new();
        let mut data = Vec::new();
        for (ext, file) in read {
            match file {
                Some(file) => data.push(file),
                None => *unreadable.entry(ext.to_string()).or_default() += 1,
            }
        }
        let subsystems = index.iter().flat_map(|i| &i.subsystems);
        let subsystem_of: HashMap<&str, &String> = subsystems
            .flat_map(|sub| {
                let listed = sub.files.iter().map(|f| &f.path).chain(&sub.key_files);
                listed.map(move |path| (path.as_str(), &sub.id))
            })
            .collect();
        let mut graph = Self::from_files(data, |p| subsystem_of.get(p).map(|s| s.to_string()));
        graph.coverage.unsupported = unsupported;
        graph.coverage.unreadable = unreadable;
        graph
    }

    /// Resolves the references between `files`.
    pub fn from_files(
        mut files: Vec<FileGraphData>,
        subsystem_of: impl Fn(&str) -> Option<String>,
    ) -> Self {
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let nodes: Vec<SymbolNode> = files.iter().flat_map(|f| f.nodes.clone()).collect();
        let (edges, mut ambiguous) = resolve::resolve(&nodes, &files, &subsystem_of);
        ambiguous.sort_by_key(|r| r.from);
        let mut into = vec![Vec::new(); nodes.len()];
        for (i, e) in edges.iter().enumerate() {
            into[e.to].push(i);
        }
        let mut guessed: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, r) in ambiguous.iter().enumerate() {
            guessed.entry(r.name.clone()).or_default().push(i);
        }
        let mut named: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            named.entry(n.name.clone()).or_default().push(i);
        }
        let subsystems = files
            .iter()
            .filter_map(|f| Some((f.rel_path.clone(), subsystem_of(&f.rel_path)?)))
            .collect();
        Self {
            nodes,
            edges,
            into,
            ambiguous,
            guessed,
            named,
            subsystems,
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
    pub fn edges(&self) -> &[GraphEdge] {
        &self.edges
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
        self.into[node].iter().map(|&i| &self.edges[i])
    }

    /// Calls between subsystems: (caller, callee) -> their number.
    pub fn subsystem_edges(&self, min_confidence: f64) -> BTreeMap<(String, String), usize> {
        let mut out = BTreeMap::new();
        for e in &self.edges {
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

    /// Breadth-first search from `root`; a visited node is not expanded again.
    fn walk(&self, root: usize, query: &GraphQuery) -> Match {
        let callers = query.mode != QueryMode::Callees;
        let trusted = |tier: ResolutionTier| tier.confidence() >= query.min_confidence;
        let follow = trusted(ResolutionTier::Ambiguous);
        let (mut hops, mut hidden) = (Vec::new(), 0);
        let mut frontier = vec![root];
        // Reported nodes; the root is one only when recursion leads back to it.
        let mut seen = HashSet::new();
        // A name's ambiguous references are read once, however many nodes have the name.
        let mut read: HashSet<&str> = HashSet::new();
        for depth in 1..=query.depth.clamp(1, MAX_DEPTH) {
            let mut level: BTreeMap<usize, Hop> = BTreeMap::new();
            let mut reach = |node: usize, via: usize, line, kind: EdgeKind, tier| {
                if seen.contains(&node) {
                    return;
                }
                let hop = level.entry(node).or_insert(Hop {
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
                let edges: Vec<&GraphEdge> = match callers {
                    true => self.calls_to(at).collect(),
                    false => self.calls_from(at).collect(),
                };
                for e in edges {
                    if trusted(e.tier) {
                        let other = if callers { e.from } else { e.to };
                        reach(other, at, e.line, e.kind, e.tier);
                    } else {
                        hidden += 1;
                    }
                }
                let guess = ResolutionTier::Ambiguous;
                if callers {
                    let node = &self.nodes[at];
                    let refs = self
                        .guessed
                        .get(&node.name)
                        .filter(|_| read.insert(&node.name));
                    for r in refs.into_iter().flatten().map(|&i| &self.ambiguous[i]) {
                        match (r.can_mean(node), follow) {
                            (true, true) => reach(r.from, at, r.line, r.kind, guess),
                            (true, false) => hidden += 1,
                            (false, _) => {}
                        }
                    }
                    continue;
                }
                let start = self.ambiguous.partition_point(|r| r.from < at);
                let own = self.ambiguous[start..].iter().take_while(|r| r.from == at);
                let mut own: Vec<&AmbiguousRef> = own.collect();
                if !follow {
                    hidden += own.len();
                    continue;
                }
                own.sort_by(|a, b| a.name.cmp(&b.name));
                for same in own.chunk_by(|a, b| a.name == b.name) {
                    let name = same[0].name.as_str();
                    let known = self.named.get(name).filter(|_| read.insert(name));
                    for &to in known.into_iter().flatten() {
                        let refs = same.iter().take(MAX_GUESSED_LINES);
                        for r in refs.filter(|r| r.can_mean(&self.nodes[to])) {
                            reach(to, at, r.line, r.kind, guess);
                        }
                    }
                }
            }
            frontier.clear();
            for (node, mut hop) in level {
                hop.lines.sort_by_key(|l| l.0);
                hop.lines.dedup();
                seen.insert(node);
                if node != root {
                    frontier.push(node);
                }
                hops.push(hop);
            }
        }
        // The calls of the declaration in the trait, when the root implements it.
        let node = &self.nodes[root];
        let declared = node.trait_name.as_deref().map(resolve::base);
        let same_name = declared.and_then(|_| self.named.get(&node.name));
        let declarations = same_name.into_iter().flatten().filter(|&&i| {
            self.nodes[i].trait_name.is_none() && self.nodes[i].owner.as_deref() == declared
        });
        let calls = declarations.flat_map(|&i| self.calls_to(i));
        let trait_callers = calls.filter(|e| trusted(e.tier)).count();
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
