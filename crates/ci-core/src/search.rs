//! Full-text retrieval over the L0 index (D18): a BM25 index with Russian and English
//! stemming. LLM reranking lives in `ci-mcp`; this module is deterministic.

use crate::analysis::file_kind::lang_ext_of_content;
use crate::analysis::lang::{adapter_for_ext, may_have_adapter, members, symbol_name};
use crate::analysis::pack::{is_safe_source, script_toc};
use crate::openviking::{extract_l0_abstract, OkfCard};
use crate::storage::{L0Index, SubsystemInfo};
use anyhow::Result;
use rust_stemmers::{Algorithm, Stemmer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, Schema, Value, STORED, STRING, TEXT};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchHit {
    pub subsystem_id: String,
    pub name: String,
    pub score: f32,
    pub summary: String,
    pub matched_symbols: Vec<String>,
    /// `path:line` of the declarations of identifiers from the query.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_in: Vec<String>,
    /// Set for a subsystem with a file that the query names: its group in the order (see
    /// [`SearchHit::group`]), inside which no other order applies.
    #[serde(skip)]
    pub file_group: Option<u8>,
}

/// Groups of hits, in their order.
const SOLE_OWNERS: u8 = 0;
const DECLARING_OWNERS: u8 = 1;
const DECLARING: u8 = 2;
const OTHER_OWNERS: u8 = 3;
const OTHERS: u8 = 4;

impl SearchHit {
    /// The group of the hit: a reranking may only reorder hits without a `file_group` inside
    /// their group.
    pub fn group(&self) -> u8 {
        match self.file_group {
            Some(group) => group,
            None if self.declared_in.is_empty() => OTHERS,
            None => DECLARING,
        }
    }
}

pub trait Retriever: Send + Sync {
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchHit>>;
}

/// Words of `text` as lower-case stems. CamelCase / snake_case identifiers contribute the
/// whole identifier and its parts; Cyrillic words use the Russian stemmer, the rest English.
fn stems(text: &str) -> Vec<String> {
    let ru = Stemmer::create(Algorithm::Russian);
    let en = Stemmer::create(Algorithm::English);
    let stem = |w: &str| -> String {
        let w = w.to_lowercase().replace('ё', "е");
        if w.chars().any(|c| ('а'..='я').contains(&c)) {
            ru.stem(&w).into_owned()
        } else {
            en.stem(&w).into_owned()
        }
    };
    let mut out = Vec::new();
    for word in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        out.push(stem(word));
        // Split at lower -> Upper boundaries (`CheckAuthToken` -> Check, Auth, Token).
        let mut parts: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut prev_lower = false;
        for c in word.chars() {
            if c.is_uppercase() && prev_lower && !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            prev_lower = c.is_lowercase();
            cur.push(c);
        }
        parts.push(cur);
        if parts.len() > 1 {
            out.extend(parts.iter().map(|p| stem(p)));
        }
    }
    out
}

fn normalized(text: &str) -> String {
    stems(text).join(" ")
}

const MAX_CARD_BYTES: u64 = 256 * 1024;

/// Reads an L1 card from inside `knowledge_dir` only: absolute paths, `..`, non-regular
/// files (e.g. `/dev/zero`) and oversized files are ignored.
fn read_card_text(knowledge_dir: &Path, rel: &str) -> Option<String> {
    let path = crate::storage::safe_join(knowledge_dir, rel)?;
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CARD_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Tag marking a test-only subsystem (see the detector); its hits come after the source ones
/// unless the query itself is about tests.
const TESTS_TAG: &str = "tests";

/// Whether the query asks about tests or benchmarks. Only the start of a word counts:
/// `latest` or `аттестация` merely contain the letters.
fn is_test_query(terms: &[String]) -> bool {
    terms.iter().any(|t| {
        ["test", "bench", "тест", "pytest", "unittest"]
            .iter()
            .any(|word| t.starts_with(word))
    })
}

const MAX_DECLARATIONS: usize = 5;

/// Words of `query` that may name a symbol: with `_` or an inner upper-case letter, or the
/// only word of the query when it has 3 characters or more. Plain words of a longer query
/// are not, so such a query reads no source.
fn identifiers(query: &str) -> Vec<&str> {
    let words: Vec<&str> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .collect();
    let single = words.len() == 1;
    words
        .into_iter()
        .filter(|w| {
            (single && w.chars().count() >= 3)
                || w.contains('_')
                || w.chars().skip(1).any(char::is_uppercase)
        })
        .collect()
}

/// Words of `query` that only a shell function can be named: with `-` or `:`, taken whole.
fn hyphenated(query: &str) -> impl Iterator<Item = &str> {
    let inner = |c: char| c.is_alphanumeric() || "_-:".contains(c);
    query
        .split(|c: char| c.is_whitespace() || "`'\"(){}[],;".contains(c))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
        .filter(move |w| is_hyphenated(w) && w.chars().all(inner))
}

fn is_hyphenated(name: &str) -> bool {
    name.contains(['-', ':'])
}

fn is_shell(ext: &str) -> bool {
    ["sh", "bash", "zsh"]
        .iter()
        .any(|s| ext.eq_ignore_ascii_case(s))
}

/// [`declarations_in`] a shell script: the functions of its `pack --toc` outline.
fn shell_declarations<'n>(
    source: &str,
    ext: &str,
    names: &[&'n str],
) -> Vec<(usize, Kind, &'n str)> {
    let wanted: HashSet<&'n str> = names.iter().copied().collect();
    script_toc(source, ext)
        .into_iter()
        .filter_map(|(line, label)| {
            let rest = label.strip_prefix("function ").unwrap_or(&label);
            let name = rest
                .trim_start()
                .split(|c: char| c == '(' || c == '{' || c.is_whitespace())
                .next()?;
            wanted.get(name).map(|n| (line, Kind::Definition, *n))
        })
        .collect()
}

/// A query word without `_` and upper-case letters: it may as well be prose.
fn is_plain(name: &str) -> bool {
    !name.contains(|c: char| c == '_' || c.is_uppercase())
}

/// What a declaration line declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// A type or a function.
    Definition,
    Impl,
    /// A public constant, variable, alias or field found by its line.
    Value,
    PrivateValue,
    /// A public value of a name that is also a type or function somewhere in the project.
    Namesake,
}

/// A header that only passes a name on.
fn is_reexport(signature: &str) -> bool {
    signature.starts_with("export {") || signature.starts_with("pub use ")
}

/// `(line, kind, name)` of the declarations of `names` in the source of a file with
/// extension `ext`. Constants, variables and fields are looked up too; next to a matching
/// symbol span only the public ones on other lines, re-exports aside. BSL names ignore case.
fn declarations_in<'n>(source: &str, ext: &str, names: &[&'n str]) -> Vec<(usize, Kind, &'n str)> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if is_shell(ext) {
        return shell_declarations(source, ext, names);
    }
    let Some(adapter) = adapter_for_ext(ext) else {
        return Vec::new();
    };
    let bsl = matches!(ext.to_ascii_lowercase().as_str(), "bsl" | "os");
    let fold = |s: &str| {
        if bsl {
            s.to_lowercase()
        } else {
            s.to_string()
        }
    };
    let folded = fold(source);
    let present: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| !is_hyphenated(n) && folded.contains(&fold(n)))
        .collect();
    if present.is_empty() {
        return Vec::new();
    }
    let spans = adapter.extract_symbol_spans(source, ext);
    let symbols: Vec<String> = spans.iter().map(|s| fold(&symbol_name(s))).collect();
    let mut out = Vec::new();
    let mut others = None;
    for name in present {
        let wanted = fold(name);
        let before = out.len();
        out.extend(
            spans
                .iter()
                .zip(&symbols)
                .filter(|(_, symbol)| **symbol == wanted)
                .map(|(span, _)| {
                    let kind = if span.kind == "impl" {
                        Kind::Impl
                    } else {
                        Kind::Definition
                    };
                    (span.line_start, kind, name)
                }),
        );
        let defined: HashSet<usize> = out[before..].iter().map(|d| d.0).collect();
        let others = others.get_or_insert_with(|| members(source, ext, &spans));
        out.extend(
            others
                .iter()
                .filter(|m| fold(&m.name) == wanted)
                .filter(|m| {
                    defined.is_empty()
                        || m.span.is_public
                            && !defined.contains(&m.span.line_start)
                            && !is_reexport(&m.span.signature)
                })
                .map(|m| {
                    let kind = if m.span.is_public {
                        Kind::Value
                    } else {
                        Kind::PrivateValue
                    };
                    (m.span.line_start, kind, name)
                }),
        );
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// [`declarations_in`] a listed file; nothing for a file `pack` would not read or one
/// that is neither a shell script nor has a language adapter.
fn declarations_of<'n>(
    root: &Path,
    canonical_root: &Path,
    path: &str,
    names: &[&'n str],
) -> Vec<(usize, Kind, &'n str)> {
    let name = Path::new(path);
    let shell = name
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_shell);
    // An adapter declares no hyphenated name, so only scripts are read for those.
    let adapted = may_have_adapter(name)
        && (name.extension().is_none() || !names.iter().all(|n| is_hyphenated(n)));
    if !(shell || adapted) || !is_safe_source(root, canonical_root, path) {
        return Vec::new();
    }
    let Ok(content) = std::fs::read_to_string(root.join(path)) else {
        return Vec::new();
    };
    declarations_in(&content, &lang_ext_of_content(name, &content), names)
}

/// Files of a subsystem, key files first; a path may repeat.
pub(crate) fn listed_paths(sub: &SubsystemInfo) -> impl Iterator<Item = &str> {
    sub.key_files
        .iter()
        .map(String::as_str)
        .chain(sub.files.iter().map(|f| f.path.as_str()))
}

/// Declarations of `names` in every listed file, each read once, on all cores.
fn scan<'a, 'n>(
    root: &Path,
    index: &'a L0Index,
    names: &[&'n str],
) -> HashMap<&'a str, Vec<(usize, Kind, &'n str)>> {
    let paths: Vec<&str> = index
        .subsystems
        .iter()
        .flat_map(listed_paths)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if paths.is_empty() {
        return HashMap::new();
    }
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let chunk = paths.len().div_ceil(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                let canonical_root = &canonical_root;
                scope.spawn(move || {
                    part.iter()
                        .map(|p| (*p, declarations_of(root, canonical_root, p, names)))
                        .filter(|(_, lines)| !lines.is_empty())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

/// `path -> (line, kind)` of the declarations to show. A public value of a name that some
/// file declares as a type or function becomes a [`Kind::Namesake`]; a private one is
/// dropped. A value of a plain name also yields to an `impl` block of that name, and a
/// private one to a public one.
fn shown_declarations<'a>(
    found: HashMap<&'a str, Vec<(usize, Kind, &str)>>,
) -> HashMap<&'a str, Vec<(usize, Kind)>> {
    let named = |wanted: Kind| -> HashSet<&str> {
        let all = found.values().flatten();
        all.filter(|d| d.1 == wanted).map(|d| d.2).collect()
    };
    let (defined, implemented) = (named(Kind::Definition), named(Kind::Impl));
    let public = named(Kind::Value);
    let shown = |(line, kind, name): (usize, Kind, &str)| {
        let yields = is_plain(name) && implemented.contains(name);
        match kind {
            Kind::Value if yields => None,
            Kind::Value if defined.contains(name) => Some((line, Kind::Namesake)),
            Kind::PrivateValue
                if yields || defined.contains(name) || is_plain(name) && public.contains(name) =>
            {
                None
            }
            _ => Some((line, kind)),
        }
    };
    found
        .into_iter()
        .map(|(path, all)| {
            let mut lines: Vec<(usize, Kind)> = all.into_iter().filter_map(shown).collect();
            lines.dedup();
            (path, lines)
        })
        .collect()
}

/// Declarations found in one subsystem.
struct Declared {
    /// `path:line` in [`Kind`] order.
    at: Vec<String>,
    impl_only: bool,
    namesake_only: bool,
}

/// Subsystem id -> the declarations of `found` in its files, for the subsystems with any.
fn group_by_subsystem<'a>(
    index: &'a L0Index,
    found: &HashMap<&str, Vec<(usize, Kind)>>,
) -> HashMap<&'a str, Declared> {
    let mut out = HashMap::new();
    for sub in &index.subsystems {
        let mut seen = HashSet::new();
        let mut all: Vec<(Kind, String)> = listed_paths(sub)
            .filter(|p| seen.insert(*p))
            .filter_map(|p| found.get(p).map(|lines| (p, lines)))
            .flat_map(|(p, lines)| {
                lines
                    .iter()
                    .map(move |(line, kind)| (*kind, format!("{p}:{line}")))
            })
            .collect();
        if all.is_empty() {
            continue;
        }
        all.sort_by_key(|(kind, _)| *kind);
        let impl_only = all.iter().all(|(kind, _)| *kind == Kind::Impl);
        let namesake_only = all.iter().all(|(kind, _)| *kind == Kind::Namesake);
        let at = all.into_iter().map(|(_, at)| at).take(MAX_DECLARATIONS);
        out.insert(
            sub.id.as_str(),
            Declared {
                at: at.collect(),
                impl_only,
                namesake_only,
            },
        );
    }
    out
}

/// A hit for a subsystem that BM25 did not rank.
fn unranked(sub: &SubsystemInfo) -> SearchHit {
    SearchHit {
        subsystem_id: sub.id.clone(),
        name: sub.name.clone(),
        score: 0.0,
        summary: sub.summary.clone(),
        matched_symbols: Vec::new(),
        declared_in: Vec::new(),
        file_group: None,
    }
}

/// Files of one subsystem that the query names.
struct Named {
    /// 0 when a name matches in its letter case too.
    case_rank: u8,
    /// `path:1`, the matches in letter case first.
    at: Vec<String>,
    /// No other subsystem has a file of one of the words that name a file of this one.
    sole: bool,
}

/// Words of `query` that name a file: with `.` or `/`, or else the whole query, which then
/// can only be a file without an extension.
fn file_words(query: &str) -> HashMap<String, HashSet<&str>> {
    let single = query.split_whitespace().count() == 1;
    let mut out: HashMap<String, HashSet<&str>> = HashMap::new();
    for word in query.split_whitespace() {
        let word = word
            .trim_start_matches(|c| "`'\"([{<«".contains(c))
            .trim_end_matches(|c| "`'\")]}>».,;:!?/".contains(c));
        let word = word.strip_prefix("./").unwrap_or(word);
        if !word.is_empty() && (single || word.contains(['.', '/'])) {
            out.entry(word.to_lowercase()).or_default().insert(word);
        }
    }
    out
}

/// `path` and each of its tails that starts after a `/`.
fn tails(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once(path).chain(path.match_indices('/').map(|(i, _)| &path[i + 1..]))
}

/// Subsystem id -> its files that `query` names by their name or the end of their path.
/// Only the paths of the index are compared, no file is read.
fn named_files<'a>(index: &'a L0Index, query: &str) -> HashMap<&'a str, Named> {
    let words = file_words(query);
    let mut out = HashMap::new();
    // Word -> the subsystems with a file it names.
    let mut owners: HashMap<&str, Vec<&str>> = HashMap::new();
    if words.is_empty() {
        return out;
    }
    for sub in &index.subsystems {
        let mut seen = HashSet::new();
        let mut all: Vec<(u8, &str)> = listed_paths(sub)
            .filter(|path| seen.insert(*path))
            .filter_map(|path| {
                let lower = path.to_lowercase();
                tails(path)
                    .zip(tails(&lower))
                    .filter_map(|(tail, folded)| {
                        let (word, written) = words.get_key_value(folded)?;
                        let of_word = owners.entry(word).or_default();
                        if of_word.last() != Some(&sub.id.as_str()) {
                            of_word.push(&sub.id);
                        }
                        Some(u8::from(!written.contains(tail)))
                    })
                    .min()
                    .map(|rank| (rank, path))
            })
            .collect();
        all.sort_by_key(|(rank, _)| *rank);
        if let Some(&(case_rank, _)) = all.first() {
            let at = all.iter().take(MAX_DECLARATIONS);
            let at = at.map(|(_, path)| format!("{path}:1")).collect();
            let sole = false;
            out.insert(
                sub.id.as_str(),
                Named {
                    case_rank,
                    at,
                    sole,
                },
            );
        }
    }
    for of_word in owners.values() {
        if let [only] = of_word[..] {
            if let Some(named) = out.get_mut(only) {
                named.sole = true;
            }
        }
    }
    out
}

/// The addresses of an owner of a named file: the files, then its declarations, with a place
/// left for a declaration when the files would fill them all.
fn addresses(files: &[String], declarations: &[String]) -> Vec<String> {
    let shown = |at: &String| files.iter().take(MAX_DECLARATIONS).any(|f| f == at);
    let reserved = usize::from(!declarations.iter().all(shown));
    let mut seen = HashSet::new();
    files
        .iter()
        .take(MAX_DECLARATIONS - reserved)
        .chain(declarations)
        .filter(|at| seen.insert(*at))
        .take(MAX_DECLARATIONS)
        .cloned()
        .collect()
}

/// Moves the addresses of `declared` to their hits.
fn attach(hits: &mut [SearchHit], declared: &mut HashMap<&str, Declared>) {
    for hit in hits {
        if let Some(d) = declared.remove(hit.subsystem_id.as_str()) {
            hit.declared_in = d.at;
        }
    }
}

struct Entry {
    name: String,
    tags: Vec<String>,
    summary: String,
    symbols: Vec<String>,
    id_stems: HashSet<String>,
}

/// In-memory tantivy index over the subsystems of an [`L0Index`].
pub struct Bm25Retriever {
    index: Index,
    reader: IndexReader,
    id: Field,
    fields: Vec<(Field, f32)>,
    entries: HashMap<String, Entry>,
}

impl Bm25Retriever {
    /// Indexes name, summary, tags, symbols, files and the L1 card abstract of every subsystem.
    pub fn build(index: &L0Index, knowledge_dir: &Path) -> Result<Self> {
        let mut sb = Schema::builder();
        let id = sb.add_text_field("id", STRING | STORED);
        let weighted = [
            ("name", 3.0f32),
            ("symbols", 3.0),
            ("summary", 2.0),
            ("tags", 1.5),
            ("card", 1.0),
            ("files", 1.0),
        ];
        let fields: Vec<(Field, f32)> = weighted
            .iter()
            .map(|(n, w)| (sb.add_text_field(n, TEXT), *w))
            .collect();
        let tindex = Index::create_in_ram(sb.build());
        let mut writer: IndexWriter = tindex.writer_with_num_threads(1, 15_000_000)?;
        let mut entries = HashMap::new();
        for sub in &index.subsystems {
            let card = read_card_text(knowledge_dir, &sub.l1_path)
                .map(|t| match OkfCard::parse(&t) {
                    Ok(c) => c.l0_abstract(),
                    Err(_) => extract_l0_abstract(&t),
                })
                .unwrap_or_default();
            let files = sub
                .files
                .iter()
                .map(|f| f.path.as_str())
                .chain(sub.key_files.iter().map(String::as_str))
                .chain(sub.entrypoints.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            let texts = [
                sub.name.clone(),
                sub.key_symbols.join(" "),
                sub.summary.clone(),
                format!("{} {}", sub.id, sub.tags.join(" ")),
                card,
                files,
            ];
            let mut doc = TantivyDocument::default();
            doc.add_text(id, &sub.id);
            for ((field, _), text) in fields.iter().zip(&texts) {
                doc.add_text(*field, normalized(text));
            }
            writer.add_document(doc)?;
            let id_and_paths = format!(
                "{} {} {}",
                sub.id,
                sub.key_files.join(" "),
                sub.files
                    .iter()
                    .map(|f| f.path.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            let id_stems: HashSet<String> = stems(&id_and_paths).into_iter().collect();
            entries.insert(
                sub.id.clone(),
                Entry {
                    name: sub.name.clone(),
                    tags: sub.tags.clone(),
                    summary: sub.summary.clone(),
                    symbols: sub.key_symbols.clone(),
                    id_stems,
                },
            );
        }
        writer.commit()?;
        let reader = tindex
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()?;
        Ok(Self {
            index: tindex,
            reader,
            id,
            fields,
            entries,
        })
    }
}

impl Bm25Retriever {
    /// [`Self::search_symbols`] behind the subsystems with a file that `query` names: exact
    /// letter case first, then test subsystems after source ones, then in BM25 order with the
    /// unmatched last. Their addresses are those files and then their declarations.
    ///
    /// When declarations raise subsystems, a file name that several subsystems have no longer
    /// puts them all first: see the groups of [`SearchHit::group`].
    pub fn search_declared(
        &self,
        root: &Path,
        index: &L0Index,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<SearchHit>> {
        let names = identifiers(query);
        let shell = hyphenated(query);
        let all: Vec<&str> = names.iter().copied().chain(shell).collect();
        let found = if all.is_empty() || top_k == 0 {
            HashMap::new()
        } else {
            shown_declarations(scan(root, index, &all))
        };
        // A hyphenated name is only ever a definition, so the identifiers decide.
        let plain_values = names.iter().all(|n| is_plain(n))
            && found
                .values()
                .flatten()
                .all(|(_, kind)| matches!(kind, Kind::Value | Kind::PrivateValue));
        let declared = group_by_subsystem(index, &found);
        let named = named_files(index, query);
        if named.is_empty() || top_k == 0 {
            return self.search_symbols(index, declared, plain_values, query, top_k);
        }
        let terms = stems(query);
        let (mut sources, mut tests) = self.ranked(&terms, self.entries.len())?;
        let mut owners = declaring(index, &named, [&mut sources, &mut tests]);
        let about_tests = is_test_query(&terms);
        owners.sort_by_key(|h| {
            let id = h.subsystem_id.as_str();
            let case_rank = named.get(id).map_or(1, |n| n.case_rank);
            (case_rank, !about_tests && self.is_tests(id))
        });
        // The subsystems that `search_symbols` puts in front for a declaration.
        let raised: HashSet<String> = if plain_values {
            HashSet::new()
        } else {
            declared.keys().map(|id| id.to_string()).collect()
        };
        for owner in &mut owners {
            let id = owner.subsystem_id.as_str();
            let files = named.get(id).map_or(&[][..], |n| &n.at);
            let symbols = declared.get(id).map_or(&[][..], |d| &d.at);
            owner.declared_in = addresses(files, symbols);
            owner.file_group = Some(match named.get(id) {
                _ if raised.is_empty() => SOLE_OWNERS,
                Some(n) if n.sole => SOLE_OWNERS,
                _ if raised.contains(id) => DECLARING_OWNERS,
                _ => OTHER_OWNERS,
            });
        }
        if raised.is_empty() {
            owners.truncate(top_k);
        }
        if owners.len() < top_k || !raised.is_empty() {
            let mut rest = self.search_symbols(index, declared, plain_values, query, top_k)?;
            rest.retain(|h| !named.contains_key(h.subsystem_id.as_str()));
            owners.extend(rest);
            // Stable: every group keeps the order it came in.
            if !raised.is_empty() {
                owners.sort_by_key(SearchHit::group);
            }
            owners.truncate(top_k);
        }
        Ok(owners)
    }

    /// [`Retriever::search`] with the subsystems that declare an identifier of `query` in
    /// front: those with nothing but namesake values last, test subsystems after source ones,
    /// `impl`-only ones after definitions, then in BM25 order with the unmatched last. Values
    /// of a plain word only add their addresses, see [`Self::search_values`].
    fn search_symbols(
        &self,
        index: &L0Index,
        mut declared: HashMap<&str, Declared>,
        plain_values: bool,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<SearchHit>> {
        if declared.is_empty() {
            return self.search(query, top_k);
        }
        if plain_values {
            return self.search_values(index, declared, query, top_k);
        }
        let (mut sources, mut tests) = self.ranked(&stems(query), self.entries.len())?;
        let mut first = declaring(index, &declared, [&mut sources, &mut tests]);
        first.sort_by_key(|h| {
            let id = h.subsystem_id.as_str();
            let found = declared.get(id);
            let impl_only = found.is_some_and(|d| d.impl_only);
            let namesake_only = found.is_some_and(|d| d.namesake_only);
            (namesake_only, self.is_tests(id), impl_only, h.score <= 0.0)
        });
        attach(&mut first, &mut declared);
        first.truncate(top_k);
        let left = top_k - first.len();
        first.extend(cut(sources, tests, left));
        Ok(first)
    }

    /// The BM25 hits as they are, with addresses. Other declaring subsystems fill the free
    /// places, source ones first and ranked ones before unmatched; a full list without any
    /// address gives up its last place.
    fn search_values(
        &self,
        index: &L0Index,
        mut declared: HashMap<&str, Declared>,
        query: &str,
        top_k: usize,
    ) -> Result<Vec<SearchHit>> {
        let mut hits = self.search(query, top_k)?;
        let (mut sources, mut tests) = self.ranked(&stems(query), self.entries.len())?;
        let mut others = declaring(index, &declared, [&mut sources, &mut tests]);
        others.retain(|o| !hits.iter().any(|h| h.subsystem_id == o.subsystem_id));
        others.sort_by_key(|h| (self.is_tests(&h.subsystem_id), h.score <= 0.0));
        // No hit has an address when every declaring subsystem is still among the others.
        if !others.is_empty() && hits.len() == top_k && others.len() == declared.len() {
            hits.pop();
        }
        let free = top_k.saturating_sub(hits.len());
        hits.extend(others.into_iter().take(free));
        attach(&mut hits, &mut declared);
        Ok(hits)
    }

    fn is_tests(&self, id: &str) -> bool {
        self.entries
            .get(id)
            .is_some_and(|e| e.tags.iter().any(|t| t == TESTS_TAG))
    }

    /// The best `limit` BM25 matches of `terms`: source hits and demoted test hits, each by
    /// score.
    fn ranked(&self, terms: &[String], limit: usize) -> Result<(Vec<SearchHit>, Vec<SearchHit>)> {
        if terms.is_empty() || limit == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut parser =
            QueryParser::for_index(&self.index, self.fields.iter().map(|(f, _)| *f).collect());
        for (field, boost) in &self.fields {
            parser.set_field_boost(*field, *boost);
        }
        let (parsed, _ignored) = parser.parse_query_lenient(&terms.join(" "));
        let searcher = self.reader.searcher();
        let top = searcher.search(&parsed, &TopDocs::with_limit(limit))?;
        let wanted: HashSet<&String> = terms.iter().collect();
        let is_test_query = is_test_query(terms);
        let mut hits = Vec::new();
        let mut tests = Vec::new();
        for (score, addr) in top {
            let doc: TantivyDocument = searcher.doc(addr)?;
            let Some(sub_id) = doc.get_first(self.id).and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(entry) = self.entries.get(sub_id) else {
                continue;
            };
            let matched_symbols = entry
                .symbols
                .iter()
                .filter(|sym| stems(sym).iter().any(|t| wanted.contains(t)))
                .cloned()
                .collect();
            let id_matches = wanted
                .iter()
                .filter(|t| entry.id_stems.contains(**t))
                .count();
            let score = score * (1.0 + 0.6 * (id_matches as f32));
            let below_sources = !is_test_query && entry.tags.iter().any(|t| t == TESTS_TAG);
            let hit = SearchHit {
                subsystem_id: sub_id.to_string(),
                name: entry.name.clone(),
                score,
                summary: entry.summary.clone(),
                matched_symbols,
                declared_in: Vec::new(),
                file_group: None,
            };
            if below_sources {
                tests.push(hit);
            } else {
                hits.push(hit);
            }
        }
        // `tests/cli.rs` matches "cli" as well as `src/cli` does, so no score factor separates
        // them reliably. Stable sort keeps the BM25 order among equal scores.
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        tests.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok((hits, tests))
    }
}

/// Moves the declaring hits out of the ranking, in order, and adds the unmatched declaring
/// subsystems after them.
fn declaring<T>(
    index: &L0Index,
    declared: &HashMap<&str, T>,
    ranking: [&mut Vec<SearchHit>; 2],
) -> Vec<SearchHit> {
    let mut first = Vec::new();
    for hits in ranking {
        let (found, rest): (Vec<_>, Vec<_>) = std::mem::take(hits)
            .into_iter()
            .partition(|h| declared.contains_key(h.subsystem_id.as_str()));
        first.extend(found);
        *hits = rest;
    }
    let ranked: HashSet<String> = first.iter().map(|h| h.subsystem_id.clone()).collect();
    for sub in &index.subsystems {
        if declared.contains_key(sub.id.as_str()) && !ranked.contains(&sub.id) {
            first.push(unranked(sub));
        }
    }
    first
}

/// The first `top_k` hits: sources, then tests.
fn cut(mut hits: Vec<SearchHit>, tests: Vec<SearchHit>, top_k: usize) -> Vec<SearchHit> {
    // Demotion must not hide a strong tests hit behind weak sources: it gets the last place.
    if top_k > 1
        && hits.len() >= top_k
        && tests
            .first()
            .is_some_and(|t| t.score > hits[top_k - 1].score)
    {
        hits.truncate(top_k - 1);
    }
    hits.extend(tests);
    hits.truncate(top_k);
    hits
}

impl Retriever for Bm25Retriever {
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchHit>> {
        let top_k = top_k.min(self.entries.len());
        if top_k == 0 {
            return Ok(Vec::new());
        }
        let limit = (top_k * 10).max(50).min(self.entries.len());
        let (hits, tests) = self.ranked(&stems(query), limit)?;
        Ok(cut(hits, tests, top_k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(id: &str, name: &str, summary: &str, symbols: &[&str]) -> SubsystemInfo {
        SubsystemInfo {
            id: id.to_string(),
            name: name.to_string(),
            summary: summary.to_string(),
            l1_path: format!("subsystems/{id}.md"),
            files: Vec::new(),
            entrypoints: Vec::new(),
            key_files: Vec::new(),
            key_symbols: symbols.iter().map(|s| s.to_string()).collect(),
            symbols_digest: None,
            tags: Vec::new(),
            test_command: None,
            tokens: 1,
            parent: None,
            summary_source: crate::storage::SummarySource::Heuristic,
            summary_model: None,
            needs_review: false,
        }
    }

    fn index() -> L0Index {
        L0Index {
            subsystems: vec![
                sub(
                    "costing",
                    "Себестоимость",
                    "Проведение документов расчёта себестоимости",
                    &["РассчитатьСебестоимость"],
                ),
                sub(
                    "auth",
                    "Аутентификация",
                    "Аутентификация и сессии пользователей",
                    &["CheckAuthToken"],
                ),
                sub(
                    "billing",
                    "Billing",
                    "Invoices and payment processing",
                    &["CreateInvoice"],
                ),
                sub(
                    "reports",
                    "Отчёты",
                    "Формирование печатных форм и отчётов",
                    &["BuildReport"],
                ),
                sub(
                    "storage",
                    "Storage",
                    "Persistent storage and caching layer",
                    &["WriteBlob"],
                ),
            ],
            ..L0Index::default()
        }
    }

    #[test]
    fn test_intent_is_matched_by_word_start() {
        for q in ["latest", "fastest", "contest", "attestation", "аттестация"] {
            assert!(!is_test_query(&stems(q)), "{q}: {:?}", stems(q));
        }
        for q in [
            "test",
            "tests",
            "testing",
            "tester",
            "testers",
            "tested",
            "bench",
            "benches",
            "benchmark",
            "benchmarks",
            "benchmarking",
            "тест",
            "тесты",
            "тестов",
            "тестами",
            "тестовый",
            "тестовые",
            "тестирование",
            "тестировать",
            "test_helper",
            "testHelper",
            "TestHelper",
            "cli_tests",
            "testcase",
            "testdata",
            "pytest",
            "unittests",
            "тестировщик",
        ] {
            assert!(is_test_query(&stems(q)), "{q}: {:?}", stems(q));
        }
    }

    #[test]
    fn card_paths_cannot_escape_the_knowledge_dir() {
        let mut idx = index();
        idx.subsystems[0].l1_path = "/dev/zero".to_string();
        idx.subsystems[1].l1_path = "../../etc/passwd".to_string();
        // Must return promptly instead of reading unbounded or foreign files.
        let r = Bm25Retriever::build(&idx, Path::new(".")).unwrap();
        assert!(!r
            .search("root", 3)
            .unwrap()
            .iter()
            .any(|h| h.subsystem_id == "auth"));
    }

    #[test]
    fn bm25_retriever_ranks_russian_stemmed_and_symbol_queries() {
        let retriever = Bm25Retriever::build(&index(), Path::new(".")).unwrap();
        let hits = retriever
            .search("расчет себестоимость документ", 3)
            .unwrap();
        assert_eq!(
            hits.first().map(|h| h.subsystem_id.as_str()),
            Some("costing"),
            "{hits:?}"
        );
        let hits = retriever.search("CheckAuthToken", 3).unwrap();
        assert_eq!(
            hits.first().map(|h| h.subsystem_id.as_str()),
            Some("auth"),
            "{hits:?}"
        );
        assert_eq!(hits[0].matched_symbols, ["CheckAuthToken"]);
        let hits = retriever.search("payments invoice", 3).unwrap();
        assert_eq!(
            hits.first().map(|h| h.subsystem_id.as_str()),
            Some("billing"),
            "{hits:?}"
        );
        assert!(retriever.search("zzzz-unknown", 3).unwrap().is_empty());
        assert!(retriever.search("   ", 3).unwrap().is_empty());
        // An absurd top_k must neither panic nor over-allocate.
        assert_eq!(retriever.search("storage", usize::MAX).unwrap().len(), 1);
    }

    #[test]
    fn tests_subsystem_ranks_below_its_parent() {
        // The tests subsystem repeats the query term, so by raw BM25 it outranks its parent.
        let mut tests = sub(
            "detector_tests",
            "Детектор",
            "детектор детектор проекта",
            &["Детектор"],
        );
        tests.tags = vec!["tests".to_string()];
        let idx = L0Index {
            subsystems: vec![
                sub("detector", "Детектор", "детектор проекта", &["Детектор"]),
                tests,
            ],
            ..L0Index::default()
        };
        let hits = Bm25Retriever::build(&idx, Path::new("."))
            .unwrap()
            .search("детектор", 2)
            .unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.subsystem_id.as_str()).collect();
        assert_eq!(ids, ["detector", "detector_tests"], "{hits:?}");
    }

    #[test]
    fn matching_name_of_a_tests_subsystem_does_not_outrank_the_source() {
        let mut source = sub("src_cli", "Src Cli", "Команды и флаги", &["run_update"]);
        source.key_files = vec!["src/cli/mod.rs".into()];
        let mut tests = sub("tests_cli", "Tests cli", "cli cli cli", &["cli_update_cli"]);
        tests.key_files = vec!["tests/cli.rs".into(), "tests/cli/update.rs".into()];
        tests.tags = vec!["tests".into()];
        let index = L0Index {
            subsystems: vec![tests, source],
            ..L0Index::default()
        };
        let retriever = Bm25Retriever::build(&index, Path::new(".")).unwrap();
        let first = |q: &str| retriever.search(q, 2).unwrap()[0].subsystem_id.clone();
        assert_eq!(first("cli"), "src_cli");
        assert_eq!(first("cli update"), "src_cli");
        // Asking for the tests still finds them first.
        assert_eq!(first("cli tests"), "tests_cli");
    }

    /// Searches three source subsystems and one tests subsystem that only differ in summary.
    fn top_ids(source: &str, tests: &str, top_k: usize) -> Vec<String> {
        let mut subsystems: Vec<_> = ["alpha", "beta", "gamma"]
            .iter()
            .map(|id| sub(id, id, source, &[]))
            .collect();
        let mut suite = sub("suite", "suite", tests, &[]);
        suite.tags = vec!["tests".into()];
        subsystems.push(suite);
        let index = L0Index {
            subsystems,
            ..L0Index::default()
        };
        let hits = Bm25Retriever::build(&index, Path::new("."))
            .unwrap()
            .search("mcp", top_k)
            .unwrap();
        hits.into_iter().map(|h| h.subsystem_id).collect()
    }

    const STRONG: &str = "mcp mcp mcp";
    const WEAK: &str = "mcp один два три четыре пять шесть семь восемь девять";

    #[test]
    fn strong_tests_hit_takes_the_last_place_instead_of_being_cut_off() {
        let ids = top_ids(WEAK, STRONG, 2);
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert_eq!(ids[1], "suite", "{ids:?}");
    }

    #[test]
    fn single_result_stays_a_source_hit() {
        assert_ne!(top_ids(WEAK, STRONG, 1), ["suite"]);
    }

    #[test]
    fn weak_tests_hit_displaces_nothing() {
        let ids = top_ids(STRONG, WEAK, 2);
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert!(!ids.contains(&"suite".to_string()), "{ids:?}");
    }

    #[test]
    fn search_ranks_test_subsystem_first_when_query_matches_its_id_or_path() {
        let mut index = L0Index::default();
        let mut rep = sub(
            "reports",
            "benchmark regression reports",
            "BENCHMARK_REPORT.md — benchmark regression reports summary",
            &[],
        );
        rep.key_files = vec!["reports/BENCHMARK_REPORT.md".into()];
        let mut bench = sub(
            "tests_regression_benchmark",
            "Tests regression_benchmark",
            "Регрессионные тесты бенчмарка",
            &["bench_search_quality_and_latency"],
        );
        bench.key_files = vec!["tests/regression_benchmark.rs".into()];
        bench.tags = vec!["tests".into()];
        index.subsystems = vec![rep, bench];

        let tmp = tempfile::tempdir().unwrap();
        let retriever = Bm25Retriever::build(&index, tmp.path()).unwrap();
        let hits = retriever.search("benchmark regression", 5).unwrap();
        assert_eq!(hits[0].subsystem_id, "tests_regression_benchmark");
    }

    /// A project whose subsystem files are not named by the index summaries or symbols.
    fn declared_root(tag: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("search_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    fn with_files(mut s: SubsystemInfo, files: &[&str]) -> SubsystemInfo {
        s.files = files
            .iter()
            .map(|p| crate::storage::SubsystemFile {
                path: p.to_string(),
                is_entrypoint: false,
                lines: 0,
            })
            .collect();
        s
    }

    fn declared(root: &Path, index: &L0Index, query: &str, top_k: usize) -> Vec<SearchHit> {
        let retriever = Bm25Retriever::build(index, root).unwrap();
        retriever
            .search_declared(root, index, query, top_k)
            .unwrap()
    }

    #[test]
    fn declaring_subsystems_go_first_and_test_ones_after_the_sources() {
        let root = declared_root(
            "order",
            &[
                ("t/h.rs", "pub fn LoadAll() {}\n"),
                ("a/x.rs", "// LoadAll\nfn other() {}\n"),
                ("b/y.rs", "\nfn LoadAll() {}\n"),
            ],
        );
        let mut suite = with_files(sub("suite", "suite", "LoadAll", &["LoadAll"]), &["t/h.rs"]);
        suite.tags = vec!["tests".into()];
        let index = L0Index {
            subsystems: vec![
                suite,
                with_files(sub("mention", "mention", "LoadAll", &[]), &["a/x.rs"]),
                with_files(sub("owner", "owner", "data", &[]), &["b/y.rs"]),
            ],
            ..L0Index::default()
        };
        let hits = declared(&root, &index, "LoadAll", 3);
        let ids: Vec<&str> = hits.iter().map(|h| h.subsystem_id.as_str()).collect();
        assert_eq!(ids, ["owner", "suite", "mention"], "{hits:?}");
        assert_eq!(hits[0].declared_in, ["b/y.rs:2"]);
        assert!(hits[2].declared_in.is_empty(), "{hits:?}");
        assert_eq!(
            declared(&root, &index, "LoadAll", 1)[0].subsystem_id,
            "owner"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn at_most_five_locations_are_reported_for_a_subsystem() {
        let names: Vec<String> = (0..8).map(|i| format!("m/f{i}.rs")).collect();
        let files: Vec<(&str, &str)> = names
            .iter()
            .map(|n| (n.as_str(), "fn run_it() {}\n"))
            .collect();
        let root = declared_root("cap", &files);
        let paths: Vec<&str> = names.iter().map(String::as_str).collect();
        let index = L0Index {
            subsystems: vec![with_files(sub("m", "m", "data", &[]), &paths)],
            ..L0Index::default()
        };
        let hits = declared(&root, &index, "where is run_it", 3);
        assert_eq!(hits[0].declared_in.len(), 5, "{hits:?}");
        assert_eq!(hits[0].declared_in[0], "m/f0.rs:1");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_query_of_plain_words_is_left_to_bm25() {
        let root = declared_root("plain", &[("a/x.rs", "fn rate() {}\nfn limits() {}\n")]);
        let index = L0Index {
            subsystems: vec![
                with_files(sub("a", "a", "data", &[]), &["a/x.rs"]),
                sub("b", "b", "rate limits", &[]),
            ],
            ..L0Index::default()
        };
        let bm25 = Bm25Retriever::build(&index, &root)
            .unwrap()
            .search("rate limits", 2)
            .unwrap();
        assert_eq!(declared(&root, &index, "rate limits", 2), bm25);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn secret_and_symlinked_paths_of_the_index_are_never_read() {
        let root = declared_root(
            "unsafe",
            &[("p/secrets.rs", "fn hidden_one() {}\n"), ("p/ok.rs", "\n")],
        );
        let outside = declared_root("unsafe_outside", &[("o.rs", "fn hidden_one() {}\n")]);
        std::os::unix::fs::symlink(outside.join("o.rs"), root.join("p/link.rs")).unwrap();
        let outside_rel = format!("../{}/o.rs", outside.file_name().unwrap().to_string_lossy());
        let index = L0Index {
            subsystems: vec![with_files(
                sub("p", "p", "data", &[]),
                &["p/secrets.rs", "p/link.rs", &outside_rel, "p/ok.rs"],
            )],
            ..L0Index::default()
        };
        assert!(declared(&root, &index, "hidden_one", 3)
            .iter()
            .all(|h| h.declared_in.is_empty()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn declarations_of_every_form_are_found_by_name() {
        // (extension, source, name, expected 1-based line)
        let table: &[(&str, &str, &str, usize)] = &[
            ("ts", "export const loadUser = async (id: string) => {\n};\n", "loadUser", 1),
            ("tsx", "export const AppView: React.FC<Props> = (props) => {\n};\n", "AppView", 1),
            ("ts", "export const useThing = useCallback((a) => {\n}, []);\n", "useThing", 1),
            ("go", "package m\n\nfunc GenMap[T any](a T) T {\n\treturn a\n}\n", "GenMap", 3),
            ("go", "package m\n\nfunc (s *S[T]) Get() T {\n}\n", "Get", 3),
            (
                "java",
                "class A {\n    @GetMapping(\"/x\") public void getOne() {\n    }\n}\n",
                "getOne",
                2,
            ),
            ("ts", "function f() {\n  const LIMIT = 1;\n}\nexport const LIMIT = 2;\n", "LIMIT", 4),
            ("js", "let counter = 0;\n", "counter", 1),
            ("kt", "class A {\n    private const val MAX = 1\n}\nfun f() {\n    val MAX = 2\n}\n", "MAX", 2),
            ("kt", "val String.firstWord: String\n    get() = this\n", "firstWord", 1),
            ("rs", "pub fn f() {\n    static SEEN: u8 = 0;\n}\nstatic mut SEEN: u8 = 0;\n", "SEEN", 4),
            ("go", "package m\n\nconst (\n\tAlpha = iota\n\tBeta, Gamma = 1, 2\n)\n", "Gamma", 5),
            ("go", "package m\n\nfunc f() {\n\tvar limit = 1\n}\n\nvar limit int\n", "limit", 7),
            ("go", "package m\n\nvar (\n\tErrA = fmt.Errorf(\n\t\t\"x %s\",\n\t\tBaseName,\n\t)\n\tErrB = errors.New(\"b\")\n)\n", "ErrB", 8),
            ("go", "package m\n\nvar (\n\tReqTotal = prometheus.NewCounterVec(\n\t\topts,\n\t)\n\tReqSeconds = 1\n)\n", "ReqSeconds", 7),
            ("go", "package m\n\nvar (\n\trootCmd = &cli.Command{\n\t\tRunE: run,\n\t}\n\tverbose bool\n)\n", "verbose", 7),
            ("py", "def f():\n    RETRIES = 1\n\nRETRIES = 2\n", "RETRIES", 4),
            ("py", "TIMEOUT: int = 3\n", "TIMEOUT", 1),
            (
                "java",
                "public class A {\n    private static final Map<String, Integer> CACHE = null;\n    void f() {\n        final int CACHE = 1;\n    }\n}\n",
                "CACHE",
                2,
            ),
            ("cs", "class A\n{\n    public const int Max = 5;\n}\n", "Max", 3),
            ("cs", "class A\n{\n    public string Name\n    {\n        get;\n    }\n}\n", "Name", 3),
            ("cs", "class A\n{\n    public int Total => 1;\n}\n", "Total", 3),
            ("bsl", "Перем Кэш Экспорт;\n\nПроцедура П()\n    Перем Кэш;\nКонецПроцедуры\n", "кэш", 1),
            ("bsl", "\nФункция ПолучитьЦену()\nКонецФункции\n", "получитьцену", 2),
            ("kt", "class A(val cb: () -> String? = { null }) {\n    companion object {\n        const val X = 1\n    }\n}\n", "X", 3),
            ("kt", "interface I {\n    fun load(): Int\n\n    companion object {\n        const val Y = 1\n    }\n}\n", "Y", 5),
            ("kt", "class B {\n    fun f() = 3\n\n    companion object {\n        const val Y = 1\n    }\n}\n", "Y", 5),
            ("js", "const add = (a) => a + 1\nclass C {\n    static LIMIT = 1\n}\n", "LIMIT", 3),
            ("rs", "\u{feff}pub struct First;\n", "First", 1),
            ("ts", "\u{feff}export const first = 1;\n", "first", 1),
            ("ts", "export interface A {\n  run: string\n}\n", "run", 2),
            ("java", "public class A {\n    public static final int RUN = 1;\n}\n", "RUN", 2),
            ("java", "public enum E { RUN }\n", "RUN", 1),
            ("go", "package m\n\nconst Run = 1\n", "Run", 3),
            ("go", "package m\n\ntype A struct {\n\tRun int\n}\n", "Run", 4),
            ("kt", "val run: Int = 1\n", "run", 1),
            ("kt", "enum class E { RUN }\n", "RUN", 1),
            ("py", "RUN = 1\n", "RUN", 1),
            ("rs", "pub struct A { pub run: u8 }\n", "run", 1),
            ("rs", "pub use dep::Run;\n", "Run", 1),
            ("js", "exports.run = run\n", "run", 1),
            ("js", "export { Run }\nfunction Run() {}\n", "Run", 2),
        ];
        for (ext, source, name, line) in table {
            let lines: Vec<usize> = declarations_in(source, ext, &[name])
                .into_iter()
                .map(|d| d.0)
                .collect();
            assert_eq!(lines, [*line], "{ext}: {name} in {source:?}");
        }
        // Supertypes, accessors and Python keywords are not declarations.
        let none: &[(&str, &str, &str)] = &[
            ("rs", "pub fn Load() {}\n", "load"),
            ("go", "package m\n\nvar (\n\tErrA = fmt.Errorf(\n\t\t\"x %s\",\n\t\tBaseName,\n\t)\n\tErrB = errors.New(\"b\")\n)\n", "BaseName"),
            ("go", "package m\n\nvar (\n\tReqTotal = prometheus.NewCounterVec(\n\t\topts,\n\t)\n\tReqSeconds = 1\n)\n", "opts"),
            ("go", "package m\n\nvar (\n\trootCmd = &cli.Command{\n\t\tRunE: run,\n\t}\n\tverbose bool\n)\n", "RunE"),
            ("java", "public class A extends Base {\n}\n", "Base"),
            ("java", "public class A extends Base\n{\n}\n", "Base"),
            ("java", "public interface A extends X {\n}\n", "X"),
            (
                "java",
                "public final class A\n        extends Base implements Y {\n}\n",
                "Y",
            ),
            ("cs", "public class Foo : FooBase {\n}\n", "FooBase"),
            ("cs", "public class Foo : FooBase\n{\n}\n", "FooBase"),
            (
                "cs",
                "public class Foo : A,\n    FooBase\n{\n}\n",
                "FooBase",
            ),
            (
                "cs",
                "class A\n{\n    public int N { get; set; }\n}\n",
                "get",
            ),
            (
                "cs",
                "class A\n{\n    public int N { get; set; }\n}\n",
                "set",
            ),
            (
                "py",
                "try:\n    pass\nexcept E:\n    pass\nelse:\n    pass\n",
                "else",
            ),
            ("py", "try:\n    pass\nfinally:\n    pass\n", "try"),
        ];
        for (ext, source, name) in none {
            let found = declarations_in(source, ext, &[name]);
            assert!(found.is_empty(), "{ext}: {name} in {source:?}: {found:?}");
        }
    }

    #[test]
    fn a_definition_outranks_impl_blocks() {
        let impls: Vec<String> = (0..6).map(|i| format!("i/f{i}.rs")).collect();
        let mut files: Vec<(&str, &str)> = impls
            .iter()
            .map(|n| (n.as_str(), "impl Debug for MyType {}\n"))
            .collect();
        files.push(("i/z.rs", "pub struct MyType;\n"));
        files.push(("only/o.rs", "impl Clone for MyType {}\n"));
        let root = declared_root("impls", &files);
        let mut own: Vec<&str> = impls.iter().map(String::as_str).collect();
        own.push("i/z.rs");
        let index = L0Index {
            subsystems: vec![
                with_files(sub("only", "only", "MyType", &["MyType"]), &["only/o.rs"]),
                with_files(sub("i", "i", "data", &[]), &own),
            ],
            ..L0Index::default()
        };
        let hits = declared(&root, &index, "MyType", 3);
        assert_eq!(hits[0].subsystem_id, "i", "{hits:?}");
        assert_eq!(hits[0].declared_in[0], "i/z.rs:1", "{hits:?}");
        assert_eq!(hits[0].declared_in.len(), 5, "{hits:?}");
        assert_eq!(hits[1].declared_in, ["only/o.rs:1"], "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unmatched_declaring_subsystems_come_after_the_ranked_ones() {
        let root = declared_root("shared", &[("s/x.rs", "fn shared_one() {}\n")]);
        let index = L0Index {
            subsystems: vec![
                with_files(sub("blind", "blind", "data", &[]), &["s/x.rs"]),
                with_files(sub("seen", "seen", "shared_one", &[]), &["s/x.rs"]),
            ],
            ..L0Index::default()
        };
        // Without files in the BM25 text only `seen` matches the query.
        let mut bare = index.clone();
        bare.subsystems.iter_mut().for_each(|s| s.files.clear());
        let hits = Bm25Retriever::build(&bare, &root)
            .unwrap()
            .search_declared(&root, &index, "shared_one", 3)
            .unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.subsystem_id.as_str()).collect();
        assert_eq!(ids, ["seen", "blind"], "{hits:?}");
        assert!(
            hits.iter().all(|h| h.declared_in == ["s/x.rs:1"]),
            "{hits:?}"
        );
        assert_eq!(hits[1].score, 0.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn one_subsystem(files: &[&str]) -> L0Index {
        L0Index {
            subsystems: vec![with_files(sub("j", "j", "data", &[]), files)],
            ..L0Index::default()
        }
    }

    #[test]
    fn a_type_goes_before_public_values_of_its_name() {
        let names: Vec<String> = (0..6).map(|i| format!("j/S{i}.java")).collect();
        let mut files: Vec<(&str, &str)> = names
            .iter()
            .map(|n| (n.as_str(), "public class Sub extends BaseType {\n}\n"))
            .collect();
        files.push(("j/Z.java", "public class BaseType {\n}\n"));
        files.push(("j/V.java", "class V {\n    public int BaseType = 1;\n}\n"));
        let root = declared_root("supertypes", &files);
        let paths: Vec<&str> = files.iter().map(|f| f.0).collect();
        let hits = declared(&root, &one_subsystem(&paths), "BaseType", 3);
        let expected = ["j/Z.java:1", "j/V.java:2"];
        assert_eq!(hits[0].declared_in, expected, "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_public_field_is_shown_after_a_function_of_its_name() {
        let root = declared_root(
            "namesake",
            &[
                ("a/field.rs", "pub struct A {\n    pub files: u8,\n}\n"),
                ("p/private.rs", "struct P {\n    files: u8,\n}\n"),
                ("t/def.rs", "fn files() {}\n"),
                ("z/def.rs", "\nfn files() {}\n"),
            ],
        );
        let index = word_index(&[
            ("holder", "files files files", "a/field.rs"),
            ("private", "files", "p/private.rs"),
            ("t_suite", "data", "t/def.rs"),
            ("owner", "data", "z/def.rs"),
        ]);
        let hits = declared(&root, &index, "files", 4);
        let expected = vec![
            ("owner", vec!["z/def.rs:2"]),
            ("t_suite", vec!["t/def.rs:1"]),
            ("holder", vec!["a/field.rs:2"]),
            ("private", Vec::new()),
        ];
        assert_eq!(addresses(&hits), expected, "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn definitions_take_the_places_of_a_subsystem_before_fields() {
        let same =
            "pub struct S {\n    pub run_it: u8,\n}\nimpl S {\n    pub fn run_it(&self) {}\n}\n";
        let names: Vec<String> = (0..5).map(|i| format!("m/f{i}.rs")).collect();
        let mut files = vec![("m/a.rs", same)];
        let root = declared_root("same_file", &files);
        let hits = declared(&root, &one_subsystem(&["m/a.rs"]), "run_it", 3);
        assert_eq!(hits[0].declared_in, ["m/a.rs:5", "m/a.rs:2"], "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);

        files.extend(names.iter().map(|n| (n.as_str(), "fn run_it() {}\n")));
        let root = declared_root("cap_fields", &files);
        let paths: Vec<&str> = files.iter().map(|f| f.0).collect();
        let hits = declared(&root, &one_subsystem(&paths), "run_it", 3);
        let expected = [
            "m/a.rs:5",
            "m/f0.rs:1",
            "m/f1.rs:1",
            "m/f2.rs:1",
            "m/f3.rs:1",
        ];
        assert_eq!(hits[0].declared_in, expected, "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Subsystems `(id, summary, file)`; a `t_` id marks a tests subsystem.
    fn word_index(subsystems: &[(&str, &str, &str)]) -> L0Index {
        L0Index {
            subsystems: subsystems
                .iter()
                .map(|(id, summary, file)| {
                    let mut s = sub(id, id, summary, &[]);
                    if id.starts_with("t_") {
                        s.tags = vec![TESTS_TAG.into()];
                    }
                    if file.is_empty() {
                        s
                    } else {
                        with_files(s, &[file])
                    }
                })
                .collect(),
            ..L0Index::default()
        }
    }

    fn addresses(hits: &[SearchHit]) -> Vec<(&str, Vec<&str>)> {
        hits.iter()
            .map(|h| {
                let at = h.declared_in.iter().map(String::as_str).collect();
                (h.subsystem_id.as_str(), at)
            })
            .collect()
    }

    const MEMBER_FILE: (&str, &str) = ("m/a.ts", "export interface A {\n  run: string\n}\n");

    #[test]
    fn a_plain_word_adds_addresses_without_reordering_bm25() {
        let root = declared_root("word", &[MEMBER_FILE]);
        let index = word_index(&[
            ("strong", "run run run", ""),
            ("weak", "run one two three", "m/a.ts"),
        ]);
        let mut expected = Bm25Retriever::build(&index, &root)
            .unwrap()
            .search("run", 3)
            .unwrap();
        assert_eq!(expected[1].subsystem_id, "weak");
        expected[1].declared_in = vec!["m/a.ts:2".into()];
        for top_k in [2, 3] {
            assert_eq!(declared(&root, &index, "run", top_k), expected);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plain_word_takes_free_places_or_the_last_one() {
        let root = declared_root(
            "places",
            &[
                MEMBER_FILE,
                ("t/a.ts", "export interface B {\n  run: string\n}\n"),
            ],
        );
        // BM25 knows nothing about the declaring subsystems.
        let index = word_index(&[
            ("t_suite", "data", "t/a.ts"),
            ("one", "run run run", ""),
            ("two", "run one two three", ""),
            ("owner", "data", "m/a.ts"),
        ]);
        let none = Vec::new;
        let owner = || ("owner", vec!["m/a.ts:2"]);
        let suite = || ("t_suite", vec!["t/a.ts:2"]);
        let table = [
            (1, vec![owner()]),
            (2, vec![("one", none()), owner()]),
            (3, vec![("one", none()), ("two", none()), owner()]),
            (5, vec![("one", none()), ("two", none()), owner(), suite()]),
        ];
        for (top_k, expected) in table {
            let hits = declared(&root, &index, "run", top_k);
            assert_eq!(addresses(&hits), expected, "top_k {top_k}");
        }
        let hits = declared(&root, &index, "run", 3);
        assert_eq!(hits[2].score, 0.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_ranked_declarer_takes_the_last_place_before_an_unmatched_one() {
        let other = ("p/a.ts", "export interface P {\n  run: string\n}\n");
        let root = declared_root("below", &[MEMBER_FILE, other]);
        let index = word_index(&[
            ("unmatched", "data", "m/a.ts"),
            ("one", "run run run", ""),
            ("two", "run run two", ""),
            (
                "weak",
                "run alpha beta gamma delta epsilon zeta eta",
                "p/a.ts",
            ),
        ]);
        let hits = declared(&root, &index, "run", 2);
        let expected = vec![("one", Vec::new()), ("weak", vec!["p/a.ts:2"])];
        assert_eq!(addresses(&hits), expected);
        assert!(hits[1].score > 0.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn values_of_a_plain_word_yield_to_stronger_declarations() {
        let private = "class C {\n  private run = 1\n}\n";
        let public = MEMBER_FILE.1;
        // (tag, files of the only subsystem, expected addresses)
        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);
        let table: &[Case] = &[
            ("alone", &[("j/p.ts", private)], &["j/p.ts:2"]),
            (
                "public",
                &[("j/p.ts", private), ("j/q.ts", public)],
                &["j/q.ts:2"],
            ),
            (
                "function",
                &[("j/p.ts", public), ("j/f.rs", "fn run() {}\n")],
                &["j/f.rs:1", "j/p.ts:2"],
            ),
        ];
        for (tag, files, expected) in table {
            let root = declared_root(tag, files);
            let paths: Vec<&str> = files.iter().map(|f| f.0).collect();
            let hits = declared(&root, &one_subsystem(&paths), "run", 3);
            assert_eq!(hits[0].declared_in, *expected, "{tag}: {hits:?}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn public_values_of_a_name_precede_private_ones() {
        let root = declared_root(
            "visibility",
            &[
                ("j/p.ts", "class C {\n  private run_it = 1\n}\n"),
                ("j/q.ts", "export interface A {\n  run_it: string\n}\n"),
            ],
        );
        let index = one_subsystem(&["j/p.ts", "j/q.ts"]);
        let hits = declared(&root, &index, "run_it", 3);
        assert_eq!(hits[0].declared_in, ["j/q.ts:2", "j/p.ts:2"], "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_word_nobody_declares_is_left_to_bm25() {
        let root = declared_root("nobody", &[("j/a.py", "try:\n    pass\nelse:\n    pass\n")]);
        let index = word_index(&[("j", "walk else", "j/a.py")]);
        let retriever = Bm25Retriever::build(&index, &root).unwrap();
        for query in ["walk", "else"] {
            assert_eq!(
                declared(&root, &index, query, 3),
                retriever.search(query, 3).unwrap()
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_shell_function_named_in_the_query_puts_its_subsystem_first() {
        let root = declared_root(
            "shell",
            &[
                ("a/a.sh", "#!/bin/sh\nstatus_get() {\n  :\n}\n"),
                ("b/b.sh", "get_status() {\n  :\n}\n"),
                ("c/c.zsh", "function switch-language-buffer {\n  :\n}\n"),
                (
                    "d/d.bash",
                    "  function git:sync() {\n    :\n  }\nrun () {\n}\n",
                ),
                ("e/tool", "#!/usr/bin/env bash\ndeploy-all() {\n  :\n}\n"),
            ],
        );
        let index = word_index(&[
            (
                "noise",
                "get status switch language buffer git sync deploy all run",
                "",
            ),
            ("a", "data", "a/a.sh"),
            ("b", "data", "b/b.sh"),
            ("c", "data", "c/c.zsh"),
            ("d", "data", "d/d.bash"),
            ("e", "data", "e/tool"),
        ]);
        for (query, id, at) in [
            ("get_status", "b", "b/b.sh:1"),
            ("status_get", "a", "a/a.sh:2"),
            ("switch-language-buffer", "c", "c/c.zsh:1"),
            ("where is `switch-language-buffer()`?", "c", "c/c.zsh:1"),
            ("git:sync", "d", "d/d.bash:1"),
            ("run", "d", "d/d.bash:4"),
            ("why does deploy-all fail", "e", "e/tool:2"),
        ] {
            let hits = declared(&root, &index, query, 3);
            assert_eq!(hits[0].subsystem_id, id, "{query}: {hits:?}");
            assert_eq!(hits[0].declared_in, [at], "{query}: {hits:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_hyphenated_word_is_matched_whole_and_only_against_shell() {
        let root = declared_root(
            "shell_whole",
            &[
                ("a/a.sh", "get-status-all() {\n  :\n}\n"),
                ("r/r.rs", "// get-status\nfn get() {}\n"),
            ],
        );
        let index = word_index(&[
            ("noise", "get status", ""),
            ("a", "data", "a/a.sh"),
            ("r", "data", "r/r.rs"),
        ]);
        let bm25 = Bm25Retriever::build(&index, &root)
            .unwrap()
            .search("get-status", 3)
            .unwrap();
        assert_eq!(declared(&root, &index, "get-status", 3), bm25);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_shell_script_of_many_functions_is_searched_in_linear_time() {
        let script: String = (0..20_000).map(|i| format!("f-{i}() {{\n}}\n")).collect();
        let root = declared_root("shell_big", &[("a/a.sh", &script)]);
        let index = one_subsystem(&["a/a.sh"]);
        let query: String = (0..2_000).map(|i| format!("f-{i} ")).collect();
        let started = std::time::Instant::now();
        let hits = declared(&root, &index, &query, 3);
        assert_eq!(hits[0].declared_in[0], "a/a.sh:1");
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An index whose subsystems have files that do not exist: names are compared, not read.
    fn named_index(subsystems: &[(&str, &str, &[&str])]) -> L0Index {
        L0Index {
            subsystems: subsystems
                .iter()
                .map(|(id, summary, files)| {
                    let mut s = with_files(sub(id, id, summary, &[]), files);
                    if id.starts_with("t_") {
                        s.tags = vec![TESTS_TAG.into()];
                    }
                    s
                })
                .collect(),
            ..L0Index::default()
        }
    }

    fn found(index: &L0Index, query: &str, top_k: usize) -> Vec<(String, Vec<String>)> {
        declared(Path::new("/nonexistent"), index, query, top_k)
            .into_iter()
            .map(|h| (h.subsystem_id, h.declared_in))
            .collect()
    }

    #[test]
    fn a_file_name_of_the_query_puts_its_owner_first() {
        let index = named_index(&[
            ("status", "get status status.nu", &["s/status.nu"]),
            ("getter", "data", &["g/get-status.nu"]),
            ("hooks", "data", &["cli/hook/guard.rs", "cli/hook/README"]),
            ("other", "guard hook", &["other/guard.rs", "o/xguard.rs"]),
            ("scripts", "data", &["bin/Run.sh", "bin/.editorconfig"]),
            ("lower", "run sh", &["low/run.sh"]),
        ]);
        for (query, id, at) in [
            ("get-status.nu", "getter", "g/get-status.nu:1"),
            ("GET-STATUS.NU", "getter", "g/get-status.nu:1"),
            (
                "why does `get-status.nu` fail?",
                "getter",
                "g/get-status.nu:1",
            ),
            ("hook/guard.rs", "hooks", "cli/hook/guard.rs:1"),
            ("fix ./cli/hook/guard.rs.", "hooks", "cli/hook/guard.rs:1"),
            ("Run.sh", "scripts", "bin/Run.sh:1"),
            ("run.sh", "lower", "low/run.sh:1"),
            (".editorconfig", "scripts", "bin/.editorconfig:1"),
            ("readme", "hooks", "cli/hook/README:1"),
        ] {
            let hits = found(&index, query, 1);
            let expected = vec![(id.to_string(), vec![at.to_string()])];
            assert_eq!(hits, expected, "{query}");
        }
    }

    #[test]
    fn a_query_that_names_no_file_is_left_as_it_was() {
        let index = named_index(&[
            (
                "a",
                "status readme guard",
                &["a/status.nu", "a/README", "a/guard.rs"],
            ),
            ("b", "usage version foo bar", &["b/usage.md"]),
        ]);
        let retriever = Bm25Retriever::build(&index, Path::new("/nonexistent")).unwrap();
        for query in [
            "unknown.nu",
            "e.g. usage of v0.10.1",
            "call foo.bar()",
            "uard.rs",
            "read the readme",
            "status",
            "and/or",
        ] {
            assert_eq!(
                declared(Path::new("/nonexistent"), &index, query, 3),
                retriever.search(query, 3).unwrap(),
                "{query}"
            );
        }
    }

    #[test]
    fn several_owners_of_a_file_name_go_in_bm25_order_with_tests_last() {
        let index = named_index(&[
            ("noise", "mod rs mod rs", &["n/lib.rs"]),
            ("t_mod", "mod rs mod rs mod rs parser", &["t/mod.rs"]),
            ("weak", "data", &["w/mod.rs"]),
            ("strong", "mod rs parser", &["s/mod.rs"]),
        ]);
        let ids = |query: &str| -> Vec<String> {
            found(&index, query, 3).into_iter().map(|h| h.0).collect()
        };
        assert_eq!(ids("mod.rs"), ["strong", "weak", "t_mod"]);
        // A query about tests does not demote them.
        assert_eq!(ids("parser tests in mod.rs")[0], "t_mod");
        // The owner of a file in a test subsystem still precedes everything else.
        assert_eq!(found(&index, "t/mod.rs", 1)[0].0, "t_mod");
    }

    #[test]
    fn a_file_owner_precedes_declarations_and_keeps_them() {
        let root = declared_root(
            "file_first",
            &[("d/d.rs", "pub fn load_all() {}\n"), ("f/f.rs", "\n")],
        );
        let index = word_index(&[("d", "load_all f rs", "d/d.rs"), ("f", "data", "f/f.rs")]);
        let hits = declared(&root, &index, "load_all in f.rs", 3);
        let expected = vec![("f", vec!["f/f.rs:1"]), ("d", vec!["d/d.rs:1"])];
        assert_eq!(addresses(&hits), expected, "{hits:?}");
        assert!(
            hits[0].file_group.is_some() && hits[1].file_group.is_none(),
            "{hits:?}"
        );
        let hits = declared(&root, &index, "load_all d.rs", 3);
        assert_eq!(addresses(&hits)[0], ("d", vec!["d/d.rs:1"]), "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Three owners of `mod.rs`, one of `only.rs`, and `decl` that declares `parse_it`;
    /// the owner `m2` declares `own_it`.
    fn common_name(tag: &str) -> (std::path::PathBuf, L0Index) {
        let root = declared_root(
            tag,
            &[
                ("m2/mod.rs", "\nfn own_it() {}\n"),
                ("d/run.rs", "\nfn parse_it() {}\n"),
            ],
        );
        let index = named_index(&[
            ("m1", "mod rs mod rs mod rs", &["m1/mod.rs"]),
            ("m2", "mod rs mod rs", &["m2/mod.rs"]),
            ("m3", "mod rs", &["m3/mod.rs"]),
            ("solo", "data", &["s/only.rs"]),
            ("decl", "data", &["d/run.rs"]),
        ]);
        (root, index)
    }

    #[test]
    fn a_common_file_name_does_not_push_out_a_declaration() {
        let (root, index) = common_name("common");
        let ids = |query: &str, top_k: usize| -> Vec<String> {
            let hits = declared(&root, &index, query, top_k);
            hits.into_iter().map(|h| h.subsystem_id).collect()
        };
        assert_eq!(ids("mod.rs", 3), ["m1", "m2", "m3"]);
        // As many owners as places: the declaring subsystem still leads them.
        assert_eq!(ids("parse_it mod.rs", 3), ["decl", "m1", "m2"]);
        assert_eq!(ids("parse_it mod.rs", 1), ["decl"]);
        // An owner that declares goes before the other declaring subsystems.
        assert_eq!(ids("parse_it own_it mod.rs", 4), ["m2", "decl", "m1", "m3"]);
        // The only owner of a file name stays first.
        assert_eq!(ids("parse_it only.rs", 2), ["solo", "decl"]);
        assert_eq!(ids("parse_it mod.rs only.rs", 3), ["solo", "decl", "m1"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn many_files_of_one_name_leave_a_place_for_a_declaration() {
        let mods: Vec<String> = (0..6).map(|i| format!("e/{i}/mod.rs")).collect();
        let root = declared_root("crowded", &[("e/run.rs", "\nfn run_engine() {}\n")]);
        let mut files: Vec<&str> = mods.iter().map(String::as_str).collect();
        files.push("e/run.rs");
        let index = named_index(&[("e", "data", &files)]);
        let hits = declared(&root, &index, "run_engine mod.rs", 3);
        let expected = [
            "e/0/mod.rs:1",
            "e/1/mod.rs:1",
            "e/2/mod.rs:1",
            "e/3/mod.rs:1",
            "e/run.rs:2",
        ];
        assert_eq!(hits[0].declared_in, expected, "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_function_of_a_secret_script_is_not_found() {
        let root = declared_root("secret_sh", &[(".env.sh", "load_key() {\n}\n")]);
        let index = one_subsystem(&[".env.sh"]);
        let hits = declared(&root, &index, "load_key", 3);
        assert!(hits.iter().all(|h| h.declared_in.is_empty()), "{hits:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
