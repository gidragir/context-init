//! Declarations of one file, and the matching of references to them. A wrong edge misleads,
//! a missing one is only reported: any doubt is left ambiguous.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::{
    AmbiguousRef, FileGraphData, GraphEdge, Receiver, RefTarget, ResolutionTier, Root, Step,
    SymbolNode, UnresolvedRef,
};
use crate::analysis::lang::{symbol_name, LanguageAdapter, SymbolSpan};

/// Candidates of one name above this are not told apart, which bounds the work per reference.
const MAX_CANDIDATES: usize = 256;
/// The most `cfg` variants linked as one target.
const MAX_TWINS: usize = 8;
/// Bound of import chains, re-exports and glob imports followed.
const MAX_HOPS: usize = 4;
const MAX_GLOBS: usize = 64;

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

/// Methods that give the type they are called on.
const KEEP: &str = "\
    as_deref as_deref_mut as_mut as_ref by_ref chain clone cloned context copied filter \
    into_iter iter iter_mut map_err ok ok_or ok_or_else peekable rev skip take to_owned \
    with_context";

/// Methods that give an element of what they are called on.
const ELEMENT: &str = "\
    find first get get_mut last last_mut first_mut max_by_key min_by_key next next_back nth pop";

/// The nodes and references of one file; `None` when its language has no graph.
pub(super) fn file_data(
    rel_path: &str,
    source: &str,
    ext: &str,
    adapter: &dyn LanguageAdapter,
) -> Option<FileGraphData> {
    let spans = adapter.extract_symbol_spans(source, ext);
    let mut refs = adapter.extract_references(source, ext, &spans)?;
    let lines: Vec<&str> = source.lines().collect();
    let module = module_of(rel_path);
    let test_file = rel_path
        .split('/')
        .any(|c| matches!(c, "tests" | "benches" | "tests.rs"));
    let mut nodes = Vec::new();
    let mut impls = Vec::new();
    let mut node_of = vec![None; spans.len()];
    // The containers around the current span, with their names and whether they are tests.
    let mut open: Vec<(&SymbolSpan, String, bool)> = Vec::new();
    for (i, span) in spans.iter().enumerate() {
        while open.last().is_some_and(|o| o.0.line_end < span.line_start) {
            open.pop();
        }
        let name = symbol_name(span);
        let attributes = lines
            .iter()
            .skip(span.line_start - 1)
            .map(|l| l.trim_start());
        let test = test_file
            || open.last().is_some_and(|o| o.2)
            || (span.kind == "mod" && matches!(name.as_str(), "tests" | "test"))
            || attributes
                .take_while(|l| l.starts_with("#["))
                .any(|l| l.contains("cfg(test)") || l.starts_with("#[test]"));
        if span.kind == "impl" {
            let (trait_name, ty) = impl_header(&span.signature);
            let owner = if name.is_empty() {
                base(ty).to_string()
            } else {
                name
            };
            if let Some(t) = trait_name {
                impls.push((owner.clone(), base(t).to_string()));
            }
            open.push((span, owner, test));
            continue;
        }
        if matches!(span.kind, "mod" | "trait") {
            open.push((span, name.clone(), test));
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
            trait_name: container
                .filter(|o| o.0.kind == "impl")
                .and_then(|o| impl_header(&o.0.signature).0)
                .map(str::to_string),
            module,
            kind: span.kind.to_string(),
            file: rel_path.to_string(),
            line: span.line_start,
            line_end: span.line_end,
            is_public: span.is_public,
            is_test: test,
        });
    }
    refs.refs.retain_mut(|r| {
        let node = node_of.get(r.from).copied().flatten();
        r.from = node.unwrap_or_default();
        node.is_some()
    });
    for t in &mut refs.types {
        t.span = t.span.and_then(|s| node_of.get(s).copied().flatten());
    }
    Some(FileGraphData {
        rel_path: rel_path.to_string(),
        nodes,
        impls,
        refs,
    })
}

/// The crate (the directory before `src`) and the module path of a file.
fn module_of(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let stem = |p: &str| p.trim_end_matches(".rs").replace('-', "_");
    let last = parts.len() - 1;
    let (krate, rest) = match parts.iter().position(|p| *p == "src") {
        Some(0) => ("crate".to_string(), &parts[1..]),
        Some(i) => (stem(parts[i - 1]), &parts[i + 1..]),
        None if parts[last] == "mod.rs" && last > 0 => (stem(parts[last - 1]), &parts[..0]),
        None => (stem(parts[last]), &parts[..0]),
    };
    let rest = rest.iter().map(|p| stem(p));
    std::iter::once(krate)
        .chain(rest.filter(|p| !matches!(p.as_str(), "mod" | "lib" | "main")))
        .collect()
}

/// The byte after the `>` that closes the `<` at the start of `s`, or where `word` first
/// stands outside angle brackets.
fn outside_angles(s: &str, word: &str) -> Option<usize> {
    let (mut depth, mut previous) = (0i32, ' ');
    for (at, c) in s.char_indices() {
        if depth == 0 && s[at..].starts_with(word) {
            return Some(at);
        }
        match c {
            '<' => depth += 1,
            '>' if previous != '-' => depth -= 1,
            _ => {}
        }
        previous = c;
    }
    None
}

/// The trait, with its arguments and without its path, and the type of an `impl` header.
fn impl_header(signature: &str) -> (Option<&str>, &str) {
    let mut rest = signature
        .split_once("impl")
        .map_or("", |s| s.1)
        .trim_start();
    if rest.starts_with('<') {
        // The parameters of the `impl` itself; the space follows their closing bracket.
        rest = outside_angles(rest, " ").map_or("", |at| rest[at..].trim_start());
    }
    let rest = outside_angles(rest, " where ").map_or(rest, |at| &rest[..at]);
    let Some(at) = outside_angles(rest, " for ") else {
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
    let inner = ty.get(open + 1..close).unwrap_or_default();
    let (mut depth, mut start, mut out) = (0i32, 0, Vec::new());
    for (at, c) in inner.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(inner[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(inner[start..].trim());
    out
}

/// The type behind smart pointers.
fn peel(mut ty: &str) -> &str {
    while matches!(base(ty), "Box" | "Rc" | "Arc" | "Cow" | "Pin") {
        match args(ty).last() {
            Some(inner) => ty = inner,
            None => break,
        }
    }
    ty.trim()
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

fn split_last(mut path: Vec<String>) -> Option<(Vec<String>, String)> {
    let name = path.pop()?;
    Some((path, name))
}

/// What a reference means.
enum Found {
    Targets(Vec<usize>, ResolutionTier),
    /// The type whose method is meant, when known.
    Ambiguous(Option<String>),
    Nothing,
}

struct File<'a> {
    module: Vec<String>,
    /// Name or alias -> the imported path.
    imports: HashMap<&'a str, Vec<String>>,
    globs: Vec<&'a [String]>,
    subsystem: Option<String>,
}

/// Lookup tables over all declarations.
struct Resolver<'a> {
    nodes: &'a [SymbolNode],
    files: Vec<File<'a>>,
    file_of: Vec<usize>,
    /// Functions and values outside `impl` and `trait`, by name.
    free: HashMap<&'a str, Vec<usize>>,
    /// Functions and values by owner and name.
    owned: HashMap<(&'a str, &'a str), Vec<usize>>,
    methods: HashMap<&'a str, Vec<usize>>,
    /// How many types have the name.
    types: HashMap<&'a str, usize>,
    traits: HashMap<&'a str, BTreeSet<&'a str>>,
    crates: HashSet<&'a str>,
    module_names: HashSet<&'a str>,
    /// Module of a file -> the file.
    modules: HashMap<Vec<String>, usize>,
    /// Field types by struct and field.
    fields: HashMap<(&'a str, &'a str), Vec<(usize, &'a str)>>,
    /// Result types of functions, types of values.
    results: HashMap<usize, &'a str>,
    /// The answer for a method name on a receiver of unknown type.
    unknown: HashMap<&'a str, Option<Vec<usize>>>,
}

/// Edges and ambiguous references of `files`, whose nodes are `nodes` in the same order.
pub(super) fn resolve(
    nodes: &[SymbolNode],
    files: &[FileGraphData],
    subsystem_of: impl Fn(&str) -> Option<String>,
) -> (Vec<GraphEdge>, BTreeMap<String, Vec<AmbiguousRef>>) {
    let mut r = Resolver {
        nodes,
        files: Vec::new(),
        file_of: Vec::new(),
        free: HashMap::new(),
        owned: HashMap::new(),
        methods: HashMap::new(),
        types: HashMap::new(),
        traits: HashMap::new(),
        crates: HashSet::new(),
        module_names: HashSet::new(),
        modules: HashMap::new(),
        fields: HashMap::new(),
        results: HashMap::new(),
        unknown: HashMap::new(),
    };
    for (i, n) in nodes.iter().enumerate() {
        r.crates.extend(n.module.first().map(String::as_str));
        r.module_names.extend(n.module.iter().map(String::as_str));
        match (n.kind.as_str(), &n.owner) {
            ("fn" | "const" | "static", None) => r.free.entry(&n.name).or_default().push(i),
            ("fn" | "const" | "static", Some(owner)) => {
                r.owned.entry((owner, &n.name)).or_default().push(i);
                if n.kind == "fn" {
                    r.methods.entry(&n.name).or_default().push(i);
                }
            }
            ("struct" | "enum" | "union", _) => *r.types.entry(&n.name).or_default() += 1,
            _ => {}
        }
    }
    let mut offsets = Vec::new();
    for (f, data) in files.iter().enumerate() {
        let offset = r.file_of.len();
        offsets.push(offset);
        r.file_of.resize(offset + data.nodes.len(), f);
        let mut file = File {
            module: module_of(&data.rel_path),
            imports: HashMap::new(),
            globs: Vec::new(),
            subsystem: subsystem_of(&data.rel_path),
        };
        for import in &data.refs.imports {
            if import.name == "*" {
                file.globs.push(&import.path);
                continue;
            }
            let mut path = import.path.clone();
            path.push(import.name.clone());
            let known_as = import.alias.as_deref().unwrap_or(&import.name);
            file.imports.insert(known_as, path);
        }
        r.modules.entry(file.module.clone()).or_insert(f);
        r.files.push(file);
        for (ty, implemented) in &data.impls {
            r.traits.entry(ty).or_default().insert(implemented);
        }
        for t in &data.refs.types {
            if let Some(owner) = &t.owner {
                let facts = r.fields.entry((owner, &t.name)).or_default();
                facts.push((f, &t.ty));
            } else if let Some(span) = t.span {
                r.results.insert(offset + span, &t.ty);
            }
        }
    }
    let mut edges = Vec::new();
    let mut ambiguous: BTreeMap<String, Vec<AmbiguousRef>> = BTreeMap::new();
    for (data, offset) in files.iter().zip(offsets) {
        for reference in &data.refs.refs {
            let from = offset + reference.from;
            let (line, kind) = (reference.line, reference.kind.clone());
            match r.reference(reference, from) {
                Found::Targets(targets, tier) => {
                    edges.extend(targets.into_iter().map(|to| GraphEdge {
                        from,
                        to,
                        kind: kind.clone(),
                        line,
                        tier,
                    }));
                }
                Found::Ambiguous(owner) => {
                    let refs = ambiguous.entry(reference.name.clone()).or_default();
                    refs.push(AmbiguousRef {
                        from,
                        line,
                        kind,
                        owner,
                        method: matches!(reference.target, RefTarget::Method(_)),
                    });
                }
                Found::Nothing => {}
            }
        }
    }
    edges.sort_by_key(|e| (e.from, e.line, e.to, std::cmp::Reverse(e.tier)));
    edges.dedup_by_key(|e| (e.from, e.line, e.to));
    (edges, ambiguous)
}

/// A bucket cut to the size that is still seen as ambiguous.
fn capped(bucket: Option<&Vec<usize>>) -> &[usize] {
    match bucket {
        Some(b) if b.len() > MAX_CANDIDATES => &b[..=MAX_TWINS],
        Some(b) => b,
        None => &[],
    }
}

impl<'a> Resolver<'a> {
    /// True when the candidates are `cfg` variants of one declaration.
    fn one_target(&self, c: &[usize]) -> bool {
        let key = |&i: &usize| {
            let n = &self.nodes[i];
            (self.file_of[i], &n.module, &n.owner, &n.trait_name)
        };
        c.len() <= MAX_TWINS && c.windows(2).all(|w| key(&w[0]) == key(&w[1]))
    }

    fn near(&self, file: usize, target: usize) -> ResolutionTier {
        let own = &self.files[file].subsystem;
        if own.is_some() && *own == self.files[self.file_of[target]].subsystem {
            ResolutionTier::SameSubsystem
        } else {
            ResolutionTier::UniqueGlobal
        }
    }

    fn found(&self, c: Vec<usize>, tier: ResolutionTier, owner: Option<&str>) -> Found {
        let c: Vec<usize> = c
            .into_iter()
            .filter(|&i| self.nodes[i].kind == "fn")
            .collect();
        match c.first() {
            None => Found::Nothing,
            Some(_) if !self.one_target(&c) => Found::Ambiguous(owner.map(str::to_string)),
            Some(_) => Found::Targets(c, tier),
        }
    }

    fn reference(&mut self, reference: &'a UnresolvedRef, from: usize) -> Found {
        let file = self.file_of[from];
        let module = &self.nodes[from].module;
        let name = reference.name.as_str();
        match &reference.target {
            RefTarget::Path(q) => match self.path(q, name, file, module) {
                Some((c, mut tier)) => {
                    if tier >= ResolutionTier::ExplicitImport
                        && c.iter().all(|&i| self.file_of[i] == file)
                    {
                        tier = ResolutionTier::SameFile;
                    }
                    let owner = q.last().filter(|s| s.starts_with(char::is_uppercase));
                    self.found(c, tier, owner.map(String::as_str))
                }
                None => Found::Nothing,
            },
            RefTarget::Method(receiver) => {
                let ty = receiver.as_ref().and_then(|r| self.eval(r, file, module));
                match ty {
                    // A single letter that no type has is a generic parameter.
                    Some(ty) if base(&ty).len() > 1 || self.types.contains_key(base(&ty)) => {
                        let c = self.method(&ty, name, &[], file);
                        let same = c.iter().all(|&i| self.file_of[i] == file);
                        let tier = if same {
                            ResolutionTier::SameFile
                        } else {
                            ResolutionTier::ReceiverType
                        };
                        self.found(c, tier, Some(base(&ty)))
                    }
                    _ => self.by_name(name, file),
                }
            }
        }
    }

    /// A method of a receiver of unknown type.
    fn by_name(&mut self, name: &'a str, file: usize) -> Found {
        let Some(all) = self.methods.get(name) else {
            return Found::Nothing;
        };
        if listed(STD_METHODS, name) {
            return Found::Ambiguous(None);
        }
        if !self.unknown.contains_key(name) {
            let of_trait = |i: usize| {
                let n = &self.nodes[i];
                n.trait_name.as_deref().map(base).or(n.owner.as_deref())
            };
            let answer = if self.one_target(all) {
                Some(all.clone())
            } else if all.iter().all(|&i| of_trait(i) == of_trait(all[0])) {
                // The declaration in the trait stands for all its implementations.
                let declared = all.iter().copied().filter(|&i| {
                    let n = &self.nodes[i];
                    n.trait_name.is_none() && n.owner.as_deref() == of_trait(all[0])
                });
                let declared: Vec<usize> = declared.take(MAX_TWINS + 1).collect();
                (!declared.is_empty() && self.one_target(&declared)).then_some(declared)
            } else {
                None
            };
            self.unknown.insert(name, answer);
        }
        match self.unknown.get(name) {
            Some(Some(c)) => Found::Targets(c.clone(), self.near(file, c[0])),
            _ => Found::Ambiguous(None),
        }
    }

    /// The path with its first segment replaced by what it imports or stands for.
    fn expand(&self, file: usize, path: &[String], module: &[String]) -> Vec<String> {
        let mut path = path.to_vec();
        let mut module = module;
        for _ in 0..MAX_HOPS {
            let Some(head) = path.first().cloned() else {
                break;
            };
            let supers = path.iter().take_while(|s| *s == "super").count();
            let (keep, skip) = match head.as_str() {
                "crate" => (module.len().min(1), 1),
                "self" => (module.len(), 1),
                "super" => (module.len().saturating_sub(supers), supers),
                _ => {
                    let Some(import) = self.files[file].imports.get(head.as_str()) else {
                        break;
                    };
                    let same = import.first() == Some(&head);
                    path.splice(..1, import.iter().cloned());
                    if same {
                        break;
                    }
                    module = &self.files[file].module;
                    continue;
                }
            };
            path.splice(..skip, module[..keep].iter().cloned());
            break;
        }
        path
    }

    /// True for a path that starts outside the project. A package with its `src` at the root
    /// is named by no directory, so in such a project an unknown crate may be that package.
    fn foreign(&self, path: &[String]) -> bool {
        let outside = |head: &String| {
            let head = head.as_str();
            matches!(head, "std" | "core" | "alloc")
                || !["crate", head].iter().any(|k| self.crates.contains(k))
                    && !self.module_names.contains(head)
        };
        path.len() > 1 && path.first().is_some_and(outside)
    }

    /// Declarations that `q::name` can mean, as seen from `module` of `file`.
    fn path(
        &self,
        q: &[String],
        name: &str,
        file: usize,
        module: &[String],
    ) -> Option<(Vec<usize>, ResolutionTier)> {
        if !q.is_empty() {
            return self.qualified(self.expand(file, q, module), name.to_string(), file, module);
        }
        let bucket = capped(self.free.get(name));
        let visible =
            |i: &&usize| self.file_of[**i] == file && module.starts_with(&self.nodes[**i].module);
        let local = bucket.iter().filter(visible);
        if let Some(depth) = local.clone().map(|&i| self.nodes[i].module.len()).max() {
            let inner = local.filter(|&&i| self.nodes[i].module.len() == depth);
            return Some((inner.copied().collect(), ResolutionTier::SameFile));
        }
        let info = &self.files[file];
        if info.imports.contains_key(name) {
            let path = self.expand(file, &[name.to_string()], module);
            let (q, name) = split_last(path).filter(|(q, _)| !q.is_empty())?;
            return self.qualified(q, name, file, module);
        }
        for glob in info.globs.iter().take(MAX_GLOBS) {
            let target = self.expand(file, glob, module);
            let inside = bucket
                .iter()
                .filter(|&&i| self.nodes[i].module.starts_with(&target));
            let inside: Vec<usize> = inside.copied().collect();
            if !inside.is_empty() {
                return Some((inside, ResolutionTier::ExplicitImport));
            }
        }
        match bucket {
            &[one] if !info.globs.is_empty() => Some((vec![one], self.near(file, one))),
            _ => None,
        }
    }

    /// [`path`](Self::path) of an expanded path.
    fn qualified(
        &self,
        mut q: Vec<String>,
        mut name: String,
        file: usize,
        module: &[String],
    ) -> Option<(Vec<usize>, ResolutionTier)> {
        for hop in 0.. {
            if matches!(q.first()?.as_str(), "std" | "core" | "alloc") {
                return None;
            }
            let last = q.last()?;
            if last.starts_with(char::is_uppercase) {
                let c = self.method(last, &name, &q[..q.len() - 1], file);
                return Some((c, ResolutionTier::ExplicitImport));
            }
            let bucket = capped(self.free.get(name.as_str()));
            let matching = |test: &dyn Fn(&[String]) -> bool| -> Vec<usize> {
                let found = bucket.iter().filter(|&&i| test(&self.nodes[i].module));
                found.copied().collect()
            };
            let child: Vec<String> = module.iter().chain(&q).cloned().collect();
            let mut c = matching(&|m| m == q);
            if c.is_empty() {
                c = matching(&|m| m == child);
            }
            if c.is_empty() {
                c = matching(&|m| m.ends_with(&q));
            }
            if c.is_empty() {
                // The module may only re-export the name.
                if let Some(&through) = self.modules.get(&q).filter(|_| hop < MAX_HOPS) {
                    let info = &self.files[through];
                    if info.imports.contains_key(name.as_str()) {
                        let path = self.expand(through, &[name], &info.module);
                        (q, name) = split_last(path).filter(|(q, _)| !q.is_empty())?;
                        continue;
                    }
                }
                c = matching(&|m| m.starts_with(&q));
            }
            if !c.is_empty() {
                return Some((c, ResolutionTier::ExplicitImport));
            }
            let krate = q.first().filter(|k| self.crates.contains(k.as_str()))?;
            let c = matching(&|m| m.first() == Some(krate));
            let tier = self.near(file, *c.first()?);
            return Some((c, tier));
        }
        None
    }

    /// Functions and values that `ty::name` can mean; `ty` may be written with its path.
    fn method(&self, ty: &str, name: &str, prefix: &[String], file: usize) -> Vec<usize> {
        let written = ty.split('<').next().unwrap_or_default();
        let written: Vec<String> = written.split("::").map(str::to_string).collect();
        let full = self.expand(file, &written, &self.files[file].module);
        if self.foreign(&full) {
            return Vec::new();
        }
        let ty = base(ty);
        let of = |owner: &str| capped(self.owned.get(&(owner, name))).to_vec();
        let mut c = of(ty);
        // An inherent method wins over one of a trait.
        if c.iter().any(|&i| self.nodes[i].trait_name.is_none()) {
            c.retain(|&i| self.nodes[i].trait_name.is_none());
        }
        if c.is_empty() {
            for implemented in self
                .traits
                .get(ty)
                .into_iter()
                .flatten()
                .take(MAX_CANDIDATES)
            {
                let defaults = of(implemented).into_iter();
                c.extend(defaults.filter(|&i| self.nodes[i].trait_name.is_none()));
            }
        }
        if self.one_target(&c) || self.types.get(ty).is_none_or(|&n| n < 2) {
            return c;
        }
        // Several types of the name: this file, then the import, then the subsystem.
        let prefix = match prefix {
            [] => full.split_last().map_or(&[][..], |s| s.1),
            _ => prefix,
        };
        let filters: [&dyn Fn(usize) -> bool; 4] = [
            &|i| self.file_of[i] == file,
            &|i| !prefix.is_empty() && self.nodes[i].module.starts_with(prefix),
            &|i| !prefix.is_empty() && self.nodes[i].module.first() == prefix.first(),
            &|i| self.near(file, i) == ResolutionTier::SameSubsystem,
        ];
        for keep in filters {
            let kept: Vec<usize> = c.iter().copied().filter(|&i| keep(i)).collect();
            if !kept.is_empty() {
                return kept;
            }
        }
        c
    }

    /// The type of a receiver, when every step to it is known.
    fn eval(&self, receiver: &Receiver, file: usize, module: &[String]) -> Option<String> {
        let mut ty = match &receiver.root {
            Root::Type(t) => t.clone(),
            Root::Item(path) => {
                let (name, q) = path.split_last()?;
                let (c, _) = self.path(q, name, file, module)?;
                let first = c.first().filter(|_| self.one_target(&c))?;
                self.results.get(first)?.to_string()
            }
        };
        for step in &receiver.steps {
            let t = peel(&ty);
            ty = match step {
                Step::Unwrap => inside(t).to_string(),
                Step::Elem => element(t)?.to_string(),
                Step::Field(field) => {
                    let facts = self.fields.get(&(base(t), field.as_str()))?;
                    let here = facts.iter().take(MAX_CANDIDATES).find(|f| f.0 == file);
                    let one = facts.first().filter(|_| facts.len() == 1);
                    here.or(one)?.1.to_string()
                }
                Step::Method(m) => self.method_result(t, m, file)?,
            };
        }
        Some(peel(&ty).to_string())
    }

    /// The type of `ty.name()`: of the project method, else known from the name.
    fn method_result(&self, ty: &str, name: &str, file: usize) -> Option<String> {
        let c = self.method(ty, name, &[], file);
        if let Some(first) = c.first() {
            let result = self.results.get(first).filter(|_| self.one_target(&c));
            return result.map(|r| r.to_string());
        }
        let out = match name {
            _ if listed(KEEP, name) => ty,
            "lock" | "read" | "write" | "borrow" | "borrow_mut" => {
                let guarded = matches!(base(ty), "Mutex" | "RwLock" | "RefCell");
                args(ty).first().filter(|_| guarded)?
            }
            _ if name.starts_with("unwrap") || name == "expect" => inside(ty),
            _ if listed(ELEMENT, name) => element(ty)?,
            "values" => return args(ty).get(1).map(|v| format!("Vec<{v}>")),
            _ => return None,
        };
        Some(out.to_string())
    }
}
