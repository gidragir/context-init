//! Full-text retrieval over the L0 index (D18): a BM25 index with Russian and English
//! stemming. LLM reranking lives in `ci-mcp`; this module is deterministic.

use crate::analysis::lang::{adapter_for_path, symbol_name};
use crate::analysis::pack::is_safe_source;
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

/// Lines of `path` that declare one of `names`; nothing for a file `pack` would not read or
/// one without a language adapter.
fn declaration_lines(root: &Path, canonical_root: &Path, path: &str, names: &[&str]) -> Vec<usize> {
    let Some(adapter) = adapter_for_path(Path::new(path)) else {
        return Vec::new();
    };
    if !is_safe_source(root, canonical_root, path) {
        return Vec::new();
    }
    let Ok(content) = std::fs::read_to_string(root.join(path)) else {
        return Vec::new();
    };
    if !names.iter().any(|n| content.contains(n)) {
        return Vec::new();
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    adapter
        .extract_symbol_spans(&content, ext)
        .iter()
        .filter(|s| names.contains(&symbol_name(s).as_str()))
        .map(|s| s.line_start)
        .collect()
}

/// Files of a subsystem, key files first; a path may repeat.
fn listed_paths(sub: &SubsystemInfo) -> impl Iterator<Item = &str> {
    sub.key_files
        .iter()
        .map(String::as_str)
        .chain(sub.files.iter().map(|f| f.path.as_str()))
}

/// Declaration lines of `names` in every listed file, each read once, on all cores.
fn scan<'a>(root: &Path, index: &'a L0Index, names: &[&str]) -> HashMap<&'a str, Vec<usize>> {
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
                        .map(|p| (*p, declaration_lines(root, canonical_root, p, names)))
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
    /// Puts the subsystems that declare an identifier of `query` in front of `hits` (test
    /// subsystems after source ones), adding the missed ones, and cuts to `top_k`.
    pub fn add_declarations(
        &self,
        root: &Path,
        index: &L0Index,
        query: &str,
        hits: Vec<SearchHit>,
        top_k: usize,
    ) -> Result<Vec<SearchHit>> {
        let names = identifiers(query);
        if names.is_empty() || top_k == 0 {
            return Ok(hits);
        }
        let found = scan(root, index, &names);
        let mut declared: HashMap<&str, Vec<String>> = HashMap::new();
        for sub in &index.subsystems {
            let mut seen = HashSet::new();
            let at: Vec<String> = listed_paths(sub)
                .filter(|p| seen.insert(*p))
                .filter_map(|p| found.get(p).map(|lines| (p, lines)))
                .flat_map(|(p, lines)| lines.iter().map(move |l| format!("{p}:{l}")))
                .take(MAX_DECLARATIONS)
                .collect();
            if !at.is_empty() {
                declared.insert(&sub.id, at);
            }
        }
        if declared.is_empty() {
            return Ok(hits);
        }
        let (mut first, rest): (Vec<_>, Vec<_>) = hits
            .into_iter()
            .partition(|h| declared.contains_key(h.subsystem_id.as_str()));
        // Declaring subsystems BM25 cut off or did not match at all, in index order.
        let ranked = self.search(query, usize::MAX)?;
        for sub in &index.subsystems {
            if !declared.contains_key(sub.id.as_str())
                || first.iter().any(|h| h.subsystem_id == sub.id)
            {
                continue;
            }
            let hit = ranked.iter().find(|h| h.subsystem_id == sub.id).cloned();
            first.push(hit.unwrap_or_else(|| SearchHit {
                subsystem_id: sub.id.clone(),
                name: sub.name.clone(),
                score: 0.0,
                summary: sub.summary.clone(),
                matched_symbols: Vec::new(),
                declared_in: Vec::new(),
            }));
        }
        first.sort_by_key(|h| {
            self.entries
                .get(&h.subsystem_id)
                .is_some_and(|e| e.tags.iter().any(|t| t == TESTS_TAG))
        });
        for hit in &mut first {
            hit.declared_in = declared
                .remove(hit.subsystem_id.as_str())
                .unwrap_or_default();
        }
        first.extend(rest);
        first.truncate(top_k);
        Ok(first)
    }
}

impl Retriever for Bm25Retriever {
    fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchHit>> {
        let terms = stems(query);
        let top_k = top_k.min(self.entries.len());
        if terms.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        let mut parser =
            QueryParser::for_index(&self.index, self.fields.iter().map(|(f, _)| *f).collect());
        for (field, boost) in &self.fields {
            parser.set_field_boost(*field, *boost);
        }
        let (parsed, _ignored) = parser.parse_query_lenient(&terms.join(" "));
        let searcher = self.reader.searcher();
        let limit = (top_k * 10).max(50).min(self.entries.len().max(1));
        let top = searcher.search(&parsed, &TopDocs::with_limit(limit))?;
        let wanted: HashSet<&String> = terms.iter().collect();
        let is_test_query = is_test_query(&terms);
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
        Ok(hits)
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
        let hits = retriever.search(query, top_k).unwrap();
        retriever
            .add_declarations(root, index, query, hits, top_k)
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
}
