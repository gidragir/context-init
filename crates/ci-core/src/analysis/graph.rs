//! The symbol graph: declarations, the calls between them, and who reaches whom.

mod resolve;
#[cfg(test)]
mod tests;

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
}

/// How a symbol is used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
        match self {
            Self::Ambiguous => 0.40,
            Self::UniqueGlobal => 0.65,
            Self::SameSubsystem => 0.75,
            Self::ReceiverType => 0.90,
            Self::ExplicitImport => 0.92,
            Self::SameFile => 0.98,
        }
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
        node.kind == "fn"
            && match &self.owner {
                Some(owner) => node.owner.as_ref() == Some(owner),
                None => self.method == node.owner.is_some(),
            }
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
    /// Edge indexes by target and by source.
    into: Vec<Vec<usize>>,
    out_of: Vec<Vec<usize>>,
    /// Ambiguous references by name, and by source as name and index in that list.
    ambiguous: BTreeMap<String, Vec<AmbiguousRef>>,
    guesses: Vec<Vec<(String, usize)>>,
    named: HashMap<String, Vec<usize>>,
    subsystems: BTreeMap<String, String>,
    files: usize,
    unsupported: BTreeMap<String, usize>,
    unreadable: BTreeMap<String, usize>,
}

impl SymbolGraph {
    /// The graph of `files`, relative to `root`, read on all cores.
    pub fn build(root: &Path, files: &[String], index: Option<&L0Index>) -> Self {
        let mut unsupported = BTreeMap::new();
        let mut sources = Vec::new();
        let mut known: HashMap<&str, bool> = HashMap::new();
        for path in files {
            let ext = path.rsplit_once('.').map_or("", |p| p.1);
            let Some(adapter) = adapter_for_ext(ext) else {
                continue;
            };
            let graph = *known
                .entry(ext)
                .or_insert_with(|| adapter.extract_references("", ext, &[]).is_some());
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
        let read: Vec<(&str, Option<FileGraphData>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = sources
                .chunks(chunk)
                .map(|part| {
                    let canonical_root = &canonical_root;
                    scope.spawn(move || {
                        let data = part.iter().map(|&(path, ext, adapter)| {
                            let data = is_safe_source(root, canonical_root, path)
                                .then(|| std::fs::read_to_string(root.join(path)).ok())
                                .flatten()
                                .and_then(|s| resolve::file_data(path, &s, ext, adapter));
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
        let mut subsystem_of = HashMap::new();
        for sub in index.iter().flat_map(|i| &i.subsystems) {
            let listed = sub.files.iter().map(|f| &f.path).chain(&sub.key_files);
            for path in listed {
                subsystem_of.entry(path.as_str()).or_insert(&sub.id);
            }
        }
        let graph = Self::from_files(data, |p| subsystem_of.get(p).map(|s| s.to_string()));
        Self {
            unsupported,
            unreadable,
            ..graph
        }
    }

    /// Resolves the references between `files`.
    pub fn from_files(
        mut files: Vec<FileGraphData>,
        subsystem_of: impl Fn(&str) -> Option<String>,
    ) -> Self {
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let nodes: Vec<SymbolNode> = files.iter().flat_map(|f| f.nodes.clone()).collect();
        let (edges, ambiguous) = resolve::resolve(&nodes, &files, &subsystem_of);
        let mut into = vec![Vec::new(); nodes.len()];
        let mut out_of = vec![Vec::new(); nodes.len()];
        for (i, e) in edges.iter().enumerate() {
            into[e.to].push(i);
            out_of[e.from].push(i);
        }
        let mut guesses = vec![Vec::new(); nodes.len()];
        for (name, refs) in &ambiguous {
            for (i, r) in refs.iter().enumerate() {
                guesses[r.from].push((name.clone(), i));
            }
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
            out_of,
            ambiguous,
            guesses,
            named,
            subsystems,
            files: files.len(),
            ..Self::default()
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

    /// The number of files in the graph.
    pub fn file_count(&self) -> usize {
        self.files
    }

    /// Source files of languages without a graph, per extension.
    pub fn unsupported(&self) -> &BTreeMap<String, usize> {
        &self.unsupported
    }

    /// Files that could not be read, per extension.
    pub fn unreadable(&self) -> &BTreeMap<String, usize> {
        &self.unreadable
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
                asked.len() <= full.clone().count() && asked.zip(full).all(|(a, b)| a == b)
            })
            .filter(|&i| {
                let file = &self.nodes[i].file;
                query.file.as_deref().is_none_or(|wanted| {
                    let head = file.strip_suffix(wanted.trim());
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
        let mut visited = HashSet::from([root]);
        let mut reported = HashSet::new();
        // A name's ambiguous references are read once, however many nodes have the name.
        let mut read: HashSet<&str> = HashSet::new();
        for depth in 1..=query.depth.clamp(1, MAX_DEPTH) {
            let mut level: BTreeMap<usize, Hop> = BTreeMap::new();
            let mut reach = |node: usize, via: usize, line, kind: &EdgeKind, tier| {
                // The root is its own caller only when it calls itself.
                if reported.contains(&node) || (node == root && depth > 1) {
                    return;
                }
                let hop = level.entry(node).or_insert(Hop {
                    node,
                    via,
                    depth,
                    lines: Vec::new(),
                    tier,
                });
                hop.lines.push((line, kind.clone()));
                hop.tier = hop.tier.min(tier);
            };
            for &at in &frontier {
                let edges = if callers { &self.into } else { &self.out_of };
                for e in edges[at].iter().map(|&i| &self.edges[i]) {
                    let other = if callers { e.from } else { e.to };
                    if trusted(e.tier) {
                        reach(other, at, e.line, &e.kind, e.tier);
                    } else {
                        hidden += 1;
                    }
                }
                let guess = ResolutionTier::Ambiguous;
                if callers {
                    let node = &self.nodes[at];
                    let Some(refs) = self.ambiguous.get(&node.name) else {
                        continue;
                    };
                    if read.insert(&node.name) {
                        for r in refs.iter().filter(|r| r.can_mean(node)) {
                            if follow {
                                reach(r.from, at, r.line, &r.kind, guess);
                            } else {
                                hidden += 1;
                            }
                        }
                    }
                } else if follow {
                    // The references of `at` are next to each other by name.
                    for same in self.guesses[at].chunk_by(|a, b| a.0 == b.0) {
                        let name = same[0].0.as_str();
                        if !read.insert(name) {
                            continue;
                        }
                        let first = same.iter().take(MAX_GUESSED_LINES);
                        let refs: Vec<&AmbiguousRef> =
                            first.map(|(_, i)| &self.ambiguous[name][*i]).collect();
                        for &to in self.named.get(name).into_iter().flatten() {
                            for r in refs.iter().filter(|r| r.can_mean(&self.nodes[to])) {
                                reach(to, at, r.line, &r.kind, guess);
                            }
                        }
                    }
                } else {
                    hidden += self.guesses[at].len();
                }
            }
            frontier.clear();
            for (node, mut hop) in level {
                hop.lines.sort_by_key(|l| l.0);
                hop.lines.dedup();
                reported.insert(node);
                if visited.insert(node) {
                    frontier.push(node);
                }
                hops.push(hop);
            }
        }
        let node = &self.nodes[root];
        let declared = node.trait_name.as_deref().map(resolve::base);
        let same_name = declared.and_then(|_| self.named.get(&node.name));
        let trait_callers = same_name
            .into_iter()
            .flatten()
            .filter(|&&i| {
                let n = &self.nodes[i];
                n.trait_name.is_none() && n.owner.as_deref() == declared
            })
            .map(|&i| {
                let calls = self.into[i].iter();
                calls.filter(|&&e| trusted(self.edges[e].tier)).count()
            })
            .sum();
        Match {
            node: root,
            hops,
            hidden,
            trait_callers,
        }
    }
}
