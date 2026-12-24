//! Declarations of one file, and the matching of references to them. A wrong edge misleads,
//! a missing one is only reported: any doubt is left ambiguous.

use std::collections::{HashMap, HashSet};

use super::{
    number, FileGraphData, GraphEdge, Meaning, RawImport, Receiver, RefTarget, ResolutionTier,
    Root, Step, SymbolNode, UnresolvedRef,
};
use crate::analysis::lang::{symbol_name, LanguageAdapter, SymbolSpan};

/// Candidates of one name above this are not told apart, which bounds the work per reference.
const MAX_CANDIDATES: usize = 256;
/// Bound of import chains followed.
const MAX_HOPS: usize = 4;

/// Method names of the standard library and common crates: on a receiver of unknown
/// type they say nothing about the target.
const STD_METHODS: &str = "\
    abs add all and_then any append as_bytes as_mut as_ref as_str body borrow build bytes call \
    canonicalize chain chars clear clone close cmp collect components contains contains_key \
    context count create dedup default display drain drop end entry eq err exists expect extend \
    extension file_name filter find finalize finish first flush fmt fold from get get_mut hash \
    id insert into into_iter is_dir is_empty is_file iter iter_mut join keys kind last len lines \
    load lock map matches max message metadata min mul name new next ok open or_else parent \
    parse path peek pop position push read read_to_end recv remove replace reserve reset resize \
    retain rev root run seek send size skip sort sort_by split start starts_with ends_with \
    status store sub sum swap take text to_path_buf to_string to_vec trim truncate unwrap update \
    values with_capacity with_extension write write_all write_str zip";

/// Whether the space separated `list` holds `name`.
fn listed(list: &str, name: &str) -> bool {
    list.split_whitespace().any(|w| w == name)
}

/// Methods that a type gets without writing them: derived, or from a blanket implementation.
const DERIVED: &str = "\
    clone clone_from cmp partial_cmp eq ne hash fmt default to_string to_owned into try_into";

/// The nodes and references of one file; `None` when its language has no graph.
pub(super) fn file_data(
    rel_path: &str,
    source: &str,
    ext: &str,
    adapter: &dyn LanguageAdapter,
    package: Option<&str>,
) -> Option<FileGraphData> {
    let spans = adapter.extract_symbol_spans(source, ext);
    let mut refs = adapter.extract_references(source, ext, &spans)?;
    let lines: Vec<&str> = source.lines().map(str::trim_start).collect();
    let module = module_of(rel_path, package);
    let test_file = rel_path
        .split('/')
        .any(|c| matches!(c, "tests" | "benches" | "tests.rs"));
    let mut nodes = Vec::new();
    let mut node_of = vec![None; spans.len()];
    // The containers around the current span: name, trait, whether it is a test.
    let mut open: Vec<(&SymbolSpan, String, Option<String>, bool)> = Vec::new();
    for (i, span) in spans.iter().enumerate() {
        while open.last().is_some_and(|o| o.0.line_end < span.line_start) {
            open.pop();
        }
        let name = symbol_name(span);
        let attributes = lines.iter().skip(span.line_start - 1);
        let test = test_file
            || open.last().is_some_and(|o| o.3)
            || (span.kind == "mod" && matches!(name.as_str(), "tests" | "test"))
            || attributes
                .take_while(|l| l.starts_with("#["))
                .any(|l| l.contains("cfg(test)") || l.starts_with("#[test]"));
        if span.kind == "impl" {
            let (trait_name, ty) = impl_header(&span.signature);
            let owner = Some(name).filter(|n| !n.is_empty());
            let owner = owner.unwrap_or_else(|| base(ty).to_string());
            let trait_name = trait_name.map(|t| base(t).to_string());
            open.push((span, owner, trait_name, test));
            continue;
        }
        if matches!(span.kind, "mod" | "trait") {
            open.push((span, name.clone(), None, test));
        }
        if span.kind == "mod" || name.is_empty() {
            continue;
        }
        // A trait is on the stack before its own node is made.
        let around = &open[..open.len() - usize::from(span.kind == "trait")];
        let container = around
            .iter()
            .rev()
            .find(|o| matches!(o.0.kind, "impl" | "trait"));
        let mut module = module.clone();
        let inline = around.iter().filter(|o| o.0.kind == "mod");
        module.extend(inline.map(|o| o.1.clone()));
        node_of[i] = Some(nodes.len());
        nodes.push(SymbolNode {
            name,
            owner: container.map(|o| o.1.clone()),
            trait_name: container.and_then(|o| o.2.clone()),
            module,
            kind: span.kind.to_string(),
            file: rel_path.to_string(),
            line: span.line_start,
            is_public: span.is_public,
            is_test: test,
        });
    }
    let to_node = |span: &mut usize| {
        let node = node_of.get(*span).copied().flatten();
        *span = node.unwrap_or_default();
        node.is_some()
    };
    refs.refs.retain_mut(|r| to_node(&mut r.from));
    refs.results.retain_mut(|r| to_node(&mut r.0));
    Some(FileGraphData {
        rel_path: rel_path.to_string(),
        module,
        nodes,
        refs,
    })
}

/// The crate (the directory before `src`) and the module path of a file.
fn module_of(path: &str, package: Option<&str>) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let stem = |p: &str| p.trim_end_matches(".rs").replace('-', "_");
    let last = parts.len() - 1;
    let named = |dir: &str| package.map_or_else(|| stem(dir), str::to_string);
    let (krate, rest) = match parts.iter().position(|p| *p == "src") {
        Some(0) => (named("crate"), &parts[1..]),
        Some(i) => (named(parts[i - 1]), &parts[i + 1..]),
        None if parts[last] == "mod.rs" && last > 0 => (stem(parts[last - 1]), &parts[..0]),
        None => (stem(parts[last]), &parts[..0]),
    };
    let rest = rest.iter().map(|p| stem(p));
    std::iter::once(krate)
        .chain(rest.filter(|p| !matches!(p.as_str(), "mod" | "lib" | "main")))
        .collect()
}

/// Where `word` first stands outside all brackets.
fn outside_brackets(s: &str, word: &str) -> Option<usize> {
    let (mut depth, mut previous) = (0i32, ' ');
    for (at, c) in s.char_indices() {
        if depth == 0 && s[at..].starts_with(word) {
            return Some(at);
        }
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' if previous != '-' => depth -= 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
        previous = c;
    }
    None
}

/// The trait, with its arguments and without its path, and the type of an `impl` header.
fn impl_header(signature: &str) -> (Option<&str>, &str) {
    let rest = signature.split_once("impl").map_or("", |s| s.1);
    let mut rest = rest.trim_start();
    if rest.starts_with('<') {
        // The parameters of the `impl` itself; the space follows their closing bracket.
        rest = outside_brackets(rest, " ").map_or("", |at| rest[at..].trim_start());
    }
    let rest = outside_brackets(rest, " where ").map_or(rest, |at| &rest[..at]);
    let Some(at) = outside_brackets(rest, " for ") else {
        return (None, rest);
    };
    let head = rest[..at].trim();
    let path = head.find('<').unwrap_or(head.len());
    let start = head[..path].rfind("::").map_or(0, |i| i + 2);
    (Some(&head[start..]), &rest[at + 5..])
}

/// The name of a type without path and arguments.
pub(super) fn base(ty: &str) -> &str {
    let ty = ty.split('<').next().unwrap_or_default();
    ty.rsplit("::").next().unwrap_or_default().trim()
}

/// The generic arguments of a type.
fn args(ty: &str) -> Vec<&str> {
    let (Some(open), Some(close)) = (ty.find('<'), ty.rfind('>')) else {
        return Vec::new();
    };
    let mut rest = ty.get(open + 1..close).unwrap_or_default();
    let mut out = Vec::new();
    while let Some(at) = outside_brackets(rest, ",") {
        out.push(rest[..at].trim());
        rest = &rest[at + 1..];
    }
    out.push(rest.trim());
    out
}

/// Types that stand for the type of their last argument.
const WRAPPERS: &str = "\
    Box Rc Arc Cow Pin MutexGuard RwLockReadGuard RwLockWriteGuard Ref RefMut LazyLock LazyCell";

/// The type behind smart pointers, guards and parentheses.
fn peel(mut ty: &str) -> &str {
    loop {
        ty = ty.trim();
        let inner = ty.strip_prefix('(').and_then(|t| t.strip_suffix(')'));
        if let Some(inner) = inner.filter(|t| outside_brackets(t, ",").is_none()) {
            ty = inner;
        }
        match args(ty).last() {
            Some(inner) if listed(WRAPPERS, base(ty)) => ty = inner,
            _ => return ty,
        }
    }
}

/// The success value of an `Option` or `Result`.
fn inside(ty: &str) -> &str {
    match args(ty).first() {
        Some(a) if matches!(base(ty), "Option" | "Result" | "LockResult") => a,
        _ => ty,
    }
}

fn element(ty: &str) -> Option<&str> {
    if let Some(slice) = ty.strip_prefix('[') {
        return slice.split(';').next().map(|s| s.trim_end_matches(']'));
    }
    let many = matches!(
        base(ty),
        "Vec" | "Option" | "HashSet" | "BTreeSet" | "VecDeque" | "Result"
    );
    args(ty).first().copied().filter(|_| many)
}

/// What a reference means.
enum Found {
    Targets(Vec<usize>, ResolutionTier),
    /// The type whose method is meant, when known, and whether it is a method.
    Ambiguous(Option<String>, bool),
    /// Nothing fits, though nothing says the target is outside the project: a method or not.
    Unmatched(bool),
    /// Outside the project, or nothing to call.
    Nothing,
}

/// The place a path or a type is written at.
#[derive(Clone, Copy)]
struct Site<'a> {
    file: usize,
    line: usize,
    module: &'a [String],
}

/// Where the first segment of a path leads.
#[derive(PartialEq)]
enum Head {
    Ours,
    /// Only the name of a module that is not visible from here.
    Elsewhere,
    External,
}

/// Lookup tables over all declarations.
#[derive(Default)]
struct Resolver<'a> {
    nodes: &'a [SymbolNode],
    data: &'a [FileGraphData],
    /// Per file: name or alias -> the `use` items of that name, `*` of the globs.
    files: Vec<HashMap<&'a str, Vec<&'a RawImport>>>,
    file_of: Vec<usize>,
    /// Functions and values outside `impl` and `trait`, by name.
    free: HashMap<&'a str, Vec<usize>>,
    /// The same by file, module and name.
    scoped: HashMap<(usize, &'a [String], &'a str), Vec<usize>>,
    /// Functions and values by owner and name.
    owned: HashMap<(&'a str, &'a str), Vec<usize>>,
    methods: HashMap<&'a str, Vec<usize>>,
    /// Methods of traits and of their implementations; `true` when a trait of the project
    /// declares one of the name.
    trait_methods: HashMap<&'a str, bool>,
    /// Names of the declared types and traits, with how many structs, enums and unions.
    types: HashMap<&'a str, usize>,
    /// The same names by file.
    declared: HashSet<(usize, &'a str)>,
    /// Every module with its parents, and their names.
    modules: HashSet<&'a [String]>,
    module_names: HashSet<&'a str>,
    /// Field types by struct and field, with the place that wrote them.
    fields: HashMap<(&'a str, &'a str), Vec<(Site<'a>, &'a str)>>,
    /// Result types of functions, types of values.
    results: HashMap<usize, &'a str>,
    /// The answer for a method name on a receiver of unknown type.
    unknown: HashMap<&'a str, Option<Vec<usize>>>,
}

/// The edges of `files`, whose nodes are `nodes` in the same order, and the numbers of what
/// the ambiguous ones can mean.
pub(super) fn resolve<'a>(
    nodes: &'a [SymbolNode],
    files: &'a [FileGraphData],
) -> (Vec<GraphEdge>, HashMap<Meaning, usize>) {
    let mut r = Resolver {
        nodes,
        data: files,
        ..Resolver::default()
    };
    // A trait stands before its methods.
    let mut traits = HashSet::new();
    for (f, data) in files.iter().enumerate() {
        let offset = r.file_of.len();
        r.file_of.resize(offset + data.nodes.len(), f);
        for (i, n) in (offset..).zip(&data.nodes) {
            let data_type = matches!(n.kind.as_str(), "struct" | "enum" | "union");
            if data_type || matches!(n.kind.as_str(), "trait" | "type") {
                *r.types.entry(&n.name).or_default() += usize::from(data_type);
                r.declared.insert((f, &n.name));
            }
            if n.kind == "trait" {
                traits.insert(n.name.as_str());
            }
            if !matches!(n.kind.as_str(), "fn" | "const" | "static") {
                continue;
            }
            let Some(owner) = &n.owner else {
                r.free.entry(&n.name).or_default().push(i);
                let key = (f, n.module.as_slice(), n.name.as_str());
                r.scoped.entry(key).or_default().push(i);
                continue;
            };
            r.owned.entry((owner, &n.name)).or_default().push(i);
            if n.kind == "fn" {
                r.methods.entry(&n.name).or_default().push(i);
                let in_trait = traits.contains(owner.as_str());
                if n.trait_name.is_some() || in_trait {
                    let declared = r.trait_methods.entry(&n.name).or_default();
                    *declared |= in_trait && n.trait_name.is_none();
                }
            }
        }
        let mut imports: HashMap<&str, Vec<&RawImport>> = HashMap::new();
        for import in &data.refs.imports {
            let known_as = import.alias.as_deref().unwrap_or(&import.name);
            imports.entry(known_as).or_default().push(import);
        }
        let modules = data.nodes.iter().map(|n| &n.module);
        for module in modules.chain([&data.module]) {
            // Parents are there when the module is.
            for end in (1..=module.len()).rev() {
                if !r.modules.insert(&module[..end]) {
                    break;
                }
                r.module_names.insert(&module[end - 1]);
            }
        }
        r.files.push(imports);
        for t in &data.refs.types {
            let at = Site {
                file: f,
                line: t.line,
                module: &data.module,
            };
            let facts = r.fields.entry((&t.owner, &t.name)).or_default();
            facts.push((at, &t.ty));
        }
        let results = data.refs.results.iter();
        r.results
            .extend(results.map(|(i, ty)| (offset + i, ty.as_str())));
    }
    let mut edges = Vec::new();
    let mut numbers = HashMap::new();
    let mut offset = 0;
    for data in files {
        for reference in &data.refs.refs {
            let from = offset + reference.from;
            let line = reference.line;
            let (name, found) = r.reference(reference, from);
            let (targets, tier) = match found {
                // A constant gives a type to a receiver but is not called.
                Found::Targets(mut c, tier) => {
                    c.retain(|&to| nodes[to].kind == "fn");
                    (c, tier)
                }
                Found::Ambiguous(owner, method) => {
                    let method = method || owner.is_some();
                    let meaning = (name.to_string(), owner, method);
                    let to = number(&mut numbers, nodes.len(), meaning);
                    (vec![to], ResolutionTier::Ambiguous)
                }
                Found::Unmatched(_) | Found::Nothing => continue,
            };
            edges.extend(targets.into_iter().map(|to| GraphEdge {
                from,
                to,
                line,
                tier,
            }));
        }
        offset += data.nodes.len();
    }
    edges.sort_by_key(|e| (e.from, e.line, e.to, std::cmp::Reverse(e.tier)));
    // Every ambiguous reference counts, also two of one line.
    edges.dedup_by(|a, b| a.to < nodes.len() && (a.from, a.line, a.to) == (b.from, b.line, b.to));
    (edges, numbers)
}

/// A bucket cut to the size that is still seen as ambiguous.
fn capped(bucket: Option<&Vec<usize>>) -> &[usize] {
    match bucket {
        Some(b) if b.len() > MAX_CANDIDATES => &b[..2],
        Some(b) => b,
        None => &[],
    }
}

impl<'a> Resolver<'a> {
    /// Several candidates; their type is told only when they share it.
    fn unsure(&self, c: &[usize]) -> Found {
        let owner = |&i: &usize| self.nodes[i].owner.as_deref();
        let first = c.first().and_then(owner);
        let shared = first.filter(|s| c.iter().all(|i| owner(i) == Some(s)));
        Found::Ambiguous(shared.map(str::to_string), first.is_some())
    }

    fn found(&self, c: Vec<usize>, tier: ResolutionTier) -> Found {
        match c.len() {
            0 => Found::Nothing,
            1 => Found::Targets(c, tier),
            _ => self.unsure(&c),
        }
    }

    /// What a reference means, and the name behind an alias.
    fn reference(&mut self, reference: &'a UnresolvedRef, from: usize) -> (&'a str, Found) {
        let file = self.file_of[from];
        let at = Site {
            file,
            line: reference.line,
            module: &self.nodes[from].module,
        };
        let mut name = reference.name.as_str();
        let found = match &reference.target {
            RefTarget::Path(q) => {
                let found = self.path(q, name, at);
                let import = self.import(at, name).flatten().filter(|_| q.is_empty());
                name = import.map_or(name, |i| &i.name);
                found
            }
            RefTarget::Method(receiver) => {
                match receiver.as_ref().and_then(|r| self.eval(r, at)) {
                    // `self` in `impl Trait for Box<T>`: the method can be that of `T`.
                    Some((ty, _)) if ty == "Option" || listed(WRAPPERS, &ty) => {
                        Found::Unmatched(true)
                    }
                    // A single letter that no type has is a generic parameter.
                    Some((ty, at)) if base(&ty).len() > 1 || self.types.contains_key(base(&ty)) => {
                        self.method(&ty, name, at)
                    }
                    _ => Found::Unmatched(true),
                }
            }
        };
        let found = match found {
            Found::Unmatched(true) => self.by_name(name),
            Found::Unmatched(false) => {
                let bucket = capped(self.free.get(name)).to_vec();
                self.found(bucket, ResolutionTier::UniqueGlobal)
            }
            Found::Targets(c, _) if c.iter().all(|&i| self.file_of[i] == file) => {
                Found::Targets(c, ResolutionTier::SameFile)
            }
            found => found,
        };
        (name, found)
    }

    /// A method of a receiver of unknown type.
    fn by_name(&mut self, name: &'a str) -> Found {
        let Some(all) = self.methods.get(name) else {
            return Found::Nothing;
        };
        if listed(STD_METHODS, name) {
            return Found::Ambiguous(None, true);
        }
        if !self.unknown.contains_key(name) {
            let of_trait = |i: usize| {
                let n = &self.nodes[i];
                n.trait_name.as_deref().or(n.owner.as_deref())
            };
            // One method, or the one declaration in a trait that stands for its implementations.
            let answer = match all[..] {
                [_] => Some(all.clone()),
                _ if all.iter().all(|&i| of_trait(i) == of_trait(all[0])) => {
                    let declared = all.iter().copied().filter(|&i| {
                        let n = &self.nodes[i];
                        n.trait_name.is_none() && n.owner.as_deref() == of_trait(all[0])
                    });
                    let declared: Vec<usize> = declared.take(2).collect();
                    (declared.len() == 1).then_some(declared)
                }
                _ => None,
            };
            self.unknown.insert(name, answer);
        }
        match self.unknown.get(name) {
            Some(Some(c)) => Found::Targets(c.clone(), ResolutionTier::UniqueGlobal),
            _ => Found::Ambiguous(None, true),
        }
    }

    /// The `use` that brings `name` to `at`: of the innermost block. `None` when that block
    /// has several.
    fn import(&self, at: Site, name: &str) -> Option<Option<&'a RawImport>> {
        let all = self.files[at.file].get(name).into_iter().flatten();
        let visible = all
            .take(MAX_CANDIDATES)
            .filter(|i| i.lines.0 <= at.line && at.line <= i.lines.1);
        let Some(best) = visible.clone().min_by_key(|i| i.lines.1 - i.lines.0) else {
            return Some(None);
        };
        let agrees = |i: &&RawImport| i.lines != best.lines || i.path == best.path;
        visible.clone().all(agrees).then_some(Some(*best))
    }

    /// The path with its first segment replaced by what it imports or stands for; `None`
    /// when the imports of that segment disagree.
    fn expand(&self, at: Site, path: &[String]) -> Option<Vec<String>> {
        let mut path = path.to_vec();
        let mut module = at.module;
        for _ in 0..MAX_HOPS {
            let Some(head) = path.first().cloned() else {
                break;
            };
            let supers = path.iter().take_while(|s| *s == "super").count();
            let (keep, skip) = match head.as_str() {
                "crate" => (module.len().min(1), 1),
                "self" => (module.len(), 1),
                // Never above the crate: the import may be of a module around this one.
                "super" => {
                    let outer = module.len().saturating_sub(supers);
                    (outer.max(module.len().min(1)), supers)
                }
                _ => {
                    let Some(import) = self.import(at, &head)? else {
                        break;
                    };
                    if import.lines.1 == usize::MAX {
                        module = &self.data[at.file].module;
                    }
                    let same = import.path.first().unwrap_or(&import.name) == &head;
                    let full = import.path.iter().chain([&import.name]).cloned();
                    path.splice(..1, full);
                    if same {
                        break;
                    }
                    continue;
                }
            };
            path.splice(..skip, module[..keep].iter().cloned());
            break;
        }
        Some(path)
    }

    /// Whether the file has glob imports, and none of a module of the project.
    fn foreign_globs(&self, at: Site) -> bool {
        let ours = |i: &&RawImport| {
            let path = self.expand(at, &i.path).unwrap_or_default();
            // The glob of an enum brings variants.
            let upper = |l: &String| l.starts_with(char::is_uppercase);
            !path.last().is_none_or(upper) && self.head(&path[0], at) != Head::External
        };
        let globs = self.files[at.file].get("*");
        globs.is_some_and(|g| !g.iter().take(MAX_CANDIDATES).any(ours))
    }

    fn head(&self, head: &str, at: Site) -> Head {
        let is = |parent: &[String]| {
            let child = [parent, &[head.to_string()]].concat();
            self.modules.contains(child.as_slice())
        };
        if matches!(head, "std" | "core" | "alloc") {
            Head::External
        } else if is(&[]) || is(at.module) || is(&self.data[at.file].module) {
            Head::Ours
        } else if self.module_names.contains(head) {
            Head::Elsewhere
        } else {
            Head::External
        }
    }

    /// What `q::name` means at `at`.
    fn path(&self, q: &[String], name: &str, at: Site) -> Found {
        let of_type = q.last().is_some_and(|t| t.starts_with(char::is_uppercase));
        let conflict = || Found::Ambiguous(None, of_type);
        if !q.is_empty() {
            let expanded = self.expand(at, q);
            return expanded.map_or_else(conflict, |q| self.qualified(&q, name, at));
        }
        // The functions of the nearest enclosing module of this file.
        let mut ends = (0..=at.module.len()).rev().take(MAX_CANDIDATES);
        let local = ends.find_map(|end| self.scoped.get(&(at.file, &at.module[..end], name)));
        let Some(import) = self.import(at, name) else {
            return conflict();
        };
        match import {
            // An import of an inner block wins over the module around it.
            Some(i) if local.is_none() || i.lines != (0, usize::MAX) => {
                let path = self.expand(at, &[name.to_string()]).unwrap_or_default();
                let path = path.split_last();
                path.map_or(Found::Nothing, |(name, q)| self.qualified(q, name, at))
            }
            _ => match local {
                Some(_) => self.found(capped(local).to_vec(), ResolutionTier::SameFile),
                // Without a glob import, a name that is not visible here is not of the project.
                None if self.files[at.file].contains_key("*") => Found::Unmatched(false),
                None => Found::Nothing,
            },
        }
    }

    /// [`path`](Self::path) of an expanded path.
    fn qualified(&self, q: &[String], name: &str, at: Site) -> Found {
        let Some(last) = q.last() else {
            return Found::Nothing;
        };
        if last.starts_with(char::is_uppercase) {
            return self.method(&q.join("::"), name, at);
        }
        match self.head(&q[0], at) {
            // `u32::name`: a method of a trait of the project.
            Head::External if self.owned.contains_key(&(last, name)) => {
                return Found::Unmatched(true);
            }
            Head::External => return Found::Nothing,
            Head::Elsewhere => return Found::Ambiguous(None, false),
            Head::Ours => {}
        }
        let c = by_module(capped(self.free.get(name)), self.nodes, q);
        match c.is_empty() {
            true => Found::Unmatched(false),
            // Below the module: it may re-export the name.
            false if !self.nodes[c[0]].module.ends_with(q) => {
                self.found(c, ResolutionTier::UniqueGlobal)
            }
            false => self.found(c, ResolutionTier::ExplicitImport),
        }
    }

    /// What `ty::name` means; `ty` is written at `at`, maybe with its path.
    fn method(&self, ty: &str, name: &str, at: Site) -> Found {
        let written = ty.split('<').next().unwrap_or_default();
        let written: Vec<String> = written.split("::").map(str::to_string).collect();
        let Some(full) = self.expand(at, &written) else {
            return Found::Ambiguous(None, true);
        };
        let holds = |a: &&str| self.types.contains_key(base(peel(a)));
        let derefs = element(ty).is_none() && args(ty).iter().any(holds);
        let (ty, prefix) = match &full[..] {
            // The type of an imported variant is the enum.
            [prefix @ .., ty, _] if ty.starts_with(char::is_uppercase) => (ty.as_str(), prefix),
            [prefix @ .., ty] => (ty.as_str(), prefix),
            [] => return Found::Nothing,
        };
        let head = prefix.first().map_or(Head::Ours, |h| self.head(h, at));
        let declared = self.types.contains_key(ty);
        // An external type has methods of the project only by a trait, or by `Deref` to an
        // argument.
        let elsewise = || match derefs || self.trait_methods.contains_key(name) {
            true => Found::Unmatched(true),
            false => Found::Nothing,
        };
        // A project type of the name is not the one the path means.
        if head == Head::External && declared {
            return elsewise();
        }
        let of = |owner: &str| capped(self.owned.get(&(owner, name))).to_vec();
        let mut c = of(ty);
        if c.is_empty() {
            return match declared {
                true if listed(DERIVED, name) && self.trait_methods.get(name) != Some(&true) => {
                    Found::Nothing
                }
                false if ty.len() > 1 => elsewise(),
                _ => Found::Unmatched(true),
            };
        }
        if head == Head::Elsewhere {
            return self.unsure(&c);
        }
        // Several types of the name: the written path, else this file, then this module.
        let several = self.types.get(ty).is_some_and(|&n| n > 1);
        if prefix.is_empty() {
            let own = |&i: &usize| self.file_of[i] == at.file;
            let near = |&i: &usize| own(&i) || self.nodes[i].module == at.module;
            // A name that only a foreign glob can bring here is not that of the project.
            let foreign = || self.foreign_globs(at) && !self.declared.contains(&(at.file, ty));
            if !c.iter().any(near) && (several || foreign()) {
                return Found::Ambiguous(None, true);
            }
            if several {
                let in_file = c.iter().any(own);
                c.retain(|i| if in_file { own(i) } else { near(i) });
            }
        } else if several {
            c = by_module(&c, self.nodes, prefix);
            if c.is_empty() {
                return self.unsure(&of(ty));
            }
        }
        // An inherent method wins over one of a trait.
        if c.iter().any(|&i| self.nodes[i].trait_name.is_none()) {
            c.retain(|&i| self.nodes[i].trait_name.is_none());
        }
        self.found(c, ResolutionTier::ReceiverType)
    }

    /// The type of a receiver and where it is written, when every step to it is known.
    fn eval(&self, receiver: &Receiver, mut at: Site<'a>) -> Option<(String, Site<'a>)> {
        let mut ty = match &receiver.root {
            Root::Type(t) => t.clone(),
            Root::Item(path) => {
                let (name, q) = path.split_last()?;
                let Found::Targets(c, _) = self.path(q, name, at) else {
                    return None;
                };
                let (result, written) = self.result(*c.first()?)?;
                at = written;
                result
            }
        };
        for step in &receiver.steps {
            let t = peel(&ty);
            ty = match step {
                Step::Unwrap => inside(t).to_string(),
                Step::Elem => element(t)?.to_string(),
                Step::Field(field) => {
                    let facts = self.fields.get(&(base(t), field.as_str()))?;
                    let here = |f: &&(Site, _)| f.0.file == at.file && !t.contains("::");
                    let mut here = facts.iter().take(MAX_CANDIDATES).filter(here);
                    let fact = match (here.next(), here.next()) {
                        (Some(one), None) => one,
                        (None, _) if facts.len() == 1 => &facts[0],
                        _ => return None,
                    };
                    at = fact.0;
                    fact.1.to_string()
                }
                Step::Method(m) => {
                    let (ty, written) = self.method_result(t, m, at)?;
                    at = written;
                    ty
                }
            };
        }
        Some((peel(&ty).to_string(), at))
    }

    /// The declared result of a node, and where it is written.
    fn result(&self, node: usize) -> Option<(String, Site<'a>)> {
        let n = &self.nodes[node];
        let at = Site {
            file: self.file_of[node],
            line: n.line,
            module: &n.module,
        };
        Some((self.results.get(&node)?.to_string(), at))
    }

    /// The type of `ty.name()`: of the project method, else known from the name.
    fn method_result(&self, ty: &str, name: &str, at: Site<'a>) -> Option<(String, Site<'a>)> {
        match self.method(ty, name, at) {
            Found::Targets(c, _) => return self.result(*c.first()?),
            Found::Ambiguous(..) => return None,
            Found::Unmatched(_) | Found::Nothing => {}
        }
        let unwraps = name.starts_with("unwrap") && name != "unwrap_err" || name == "expect";
        unwraps.then(|| (inside(ty).to_string(), at))
    }
}

/// The candidates in the module `q`, else ending with it, else below it (it may only
/// re-export the name).
fn by_module(c: &[usize], nodes: &[SymbolNode], q: &[String]) -> Vec<usize> {
    let mut found = (0..3).map(|way| {
        let fits = |&i: &usize| match way {
            0 => nodes[i].module == q,
            1 => nodes[i].module.ends_with(q),
            _ => nodes[i].module.starts_with(q),
        };
        c.iter().copied().filter(fits).collect::<Vec<_>>()
    });
    found.find(|c| !c.is_empty()).unwrap_or_default()
}
