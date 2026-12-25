//! Content metrics of project files (lines, BPE tokens, symbols), cached at three levels:
//!
//! 1. [`AnalyzedFileCache`] — one analysis run: every file is read at most once per set of
//!    requested metrics, and the computed tokens are handed on (`ProjectAnalysis`).
//! 2. A process-wide memo (repeated MCP `context_check` calls on an unchanged tree).
//! 3. An optional [`DiskMetricsCache`] at `<StoragePaths::cache_dir>/<project_hash>/metrics_v2.json`,
//!    strictly outside the working tree (never in `L0_index.json`, see `l0_omits_volatile_fields`).
//!
//! Entries of levels 2 and 3 are keyed by `(len, modified_nanos)`. A file modified less than
//! [`RACY_WINDOW_NANOS`] before its entry was recorded may have changed again within the
//! mtime granularity, so its content is re-hashed (`sha2::Sha256`) before the entry is used.
//! Disk entries also carry [`CACHE_VERSION`]; any mismatch, a missing or corrupted file is a
//! plain cache miss.

use crate::analysis::file_kind::{lang_ext, script_ext};
use crate::analysis::scan::{has_binary_extension, header_is_binary};
use crate::config::StoragePaths;
use crate::tokens::count_tokens;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// File name of the disk cache inside `<cache_dir>/<project_hash>/`.
pub const METRICS_CACHE_FILE: &str = "metrics_v2.json";

/// Entries recorded less than this long after the file's mtime are verified by SHA-256.
pub const RACY_WINDOW_NANOS: u64 = 2_000_000_000;

/// Metrics derived from a file's content alone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMetrics {
    /// `lines().count()` of the UTF-8 text; `0` when the file is not valid UTF-8.
    pub lines: usize,
    /// The whole file is valid UTF-8.
    pub text: bool,
    /// Binary by extension, NUL byte or invalid UTF-8 in the first 8 KiB (`is_likely_binary`).
    pub binary: bool,
    /// `estimate_tokens_fast` of a non-binary text file, else `0`.
    pub fast_tokens: usize,
    /// BPE (`cl100k_base`) tokens; `0` for binary or non-UTF-8 files. Filled on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpe_tokens: Option<usize>,
    /// Shallow symbols (`deep = false`). Filled on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbols: Option<Vec<String>>,
    /// Deep symbols (`deep = true`). Filled on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_symbols: Option<Vec<String>>,
    /// SHA-256 of all public symbols, empty without any. Filled on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbols_digest: Option<String>,
}

/// Optional metrics a caller needs on top of the always-computed ones.
#[derive(Debug, Clone, Copy, Default)]
struct Need {
    bpe: bool,
    symbols: Option<bool>,
    digest: bool,
}

impl FileMetrics {
    fn from_bytes(rel: &str, bytes: &[u8]) -> Self {
        let text = std::str::from_utf8(bytes).ok();
        let binary = has_binary_extension(Path::new(rel)) || header_is_binary(bytes);
        Self {
            lines: text.map_or(0, |t| t.lines().count()),
            text: text.is_some(),
            binary,
            fast_tokens: match text {
                Some(t) if !binary => crate::analysis::detector::estimate_tokens_fast(t),
                _ => 0,
            },
            ..Self::default()
        }
    }

    /// Metrics of a file that cannot be read: everything empty.
    fn unreadable(rel: &str) -> Self {
        Self {
            binary: has_binary_extension(Path::new(rel)),
            bpe_tokens: Some(0),
            symbols: Some(Vec::new()),
            deep_symbols: Some(Vec::new()),
            symbols_digest: Some(String::new()),
            ..Self::default()
        }
    }

    fn symbols_slot(&mut self, deep: bool) -> &mut Option<Vec<String>> {
        if deep {
            &mut self.deep_symbols
        } else {
            &mut self.symbols
        }
    }

    fn satisfies(&self, need: Need) -> bool {
        (!need.bpe || self.bpe_tokens.is_some())
            && (!need.digest || self.symbols_digest.is_some())
            && need.symbols.is_none_or(|deep| {
                if deep {
                    self.deep_symbols.is_some()
                } else {
                    self.symbols.is_some()
                }
            })
    }

    /// Computes the missing optional metrics in `need` from the file's `text`.
    fn fill(&mut self, rel: &str, text: Option<&str>, need: Need) {
        if need.digest && self.symbols_digest.is_none() {
            self.symbols_digest = Some(match text {
                Some(t) if !self.binary => symbols_digest(rel, t),
                _ => String::new(),
            });
        }
        if need.bpe && self.bpe_tokens.is_none() {
            self.bpe_tokens = Some(match text {
                Some(t) if !self.binary => count_tokens(t),
                _ => 0,
            });
        }
        if let Some(deep) = need.symbols {
            let slot = self.symbols_slot(deep);
            if slot.is_none() {
                *slot = Some(text.map_or_else(Vec::new, |t| {
                    crate::analysis::detector::compute_symbols(rel, t, deep)
                }));
            }
        }
    }

    fn merge_missing(&mut self, other: FileMetrics) {
        if self.symbols_digest.is_none() {
            self.symbols_digest = other.symbols_digest;
        }
        if self.bpe_tokens.is_none() {
            self.bpe_tokens = other.bpe_tokens;
        }
        if self.symbols.is_none() {
            self.symbols = other.symbols;
        }
        if self.deep_symbols.is_none() {
            self.deep_symbols = other.deep_symbols;
        }
    }
}

/// SHA-256 hex of the sorted, deduplicated public symbols of `text`; empty without any.
fn symbols_digest(rel: &str, text: &str) -> String {
    let symbols: BTreeSet<String> = crate::analysis::detector::all_public_symbols(rel, text)
        .into_iter()
        .collect();
    if symbols.is_empty() {
        return String::new();
    }
    let joined: Vec<String> = symbols.into_iter().collect();
    sha256_hex(joined.join("\n").as_bytes())
}

/// One cached file: the stat and content hash it was computed for, plus its metrics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedFileEntry {
    pub len: u64,
    pub modified_nanos: u64,
    pub sha256_hex: String,
    pub ci_core_version: String,
    /// When the entry was (re)validated against the file content.
    pub recorded_nanos: u64,
    #[serde(flatten)]
    pub metrics: FileMetrics,
}

impl CachedFileEntry {
    fn matches_stat(&self, len: u64, modified_nanos: u64) -> bool {
        modified_nanos != 0 && self.len == len && self.modified_nanos == modified_nanos
    }

    /// The file was last modified well before the entry was recorded, so equal
    /// `(len, mtime)` cannot hide a same-second rewrite.
    fn trusted_without_read(&self) -> bool {
        self.modified_nanos.saturating_add(RACY_WINDOW_NANOS) < self.recorded_nanos
    }
}

/// Hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Stable directory name of a project inside `cache_dir`: the SHA-256 (first 128 bits, hex)
/// of its canonical root path.
pub fn project_hash(root: &Path) -> String {
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut hex = sha256_hex(canonical.to_string_lossy().as_bytes());
    hex.truncate(32);
    hex
}

fn now_nanos() -> u64 {
    nanos_since_epoch(SystemTime::now())
}

fn nanos_since_epoch(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

#[derive(Serialize, Deserialize)]
struct DiskFile {
    ci_core_version: String,
    entries: BTreeMap<String, CachedFileEntry>,
}

/// Key of the disk cache: the package version and the fingerprint of the crate sources, so
/// two builds of one version with different analysis code never share metrics.
const CACHE_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "+",
    env!("CONTEXT_INIT_SOURCE_FINGERPRINT")
);

/// Persistent per-project metrics at `<cache_dir>/<project_hash>/metrics_v2.json`.
#[derive(Debug)]
pub struct DiskMetricsCache {
    path: PathBuf,
    root: PathBuf,
    version: String,
    entries: BTreeMap<String, CachedFileEntry>,
    touched: BTreeSet<String>,
    dirty: bool,
}

impl DiskMetricsCache {
    /// Loads the cache of `root` from `cache_dir` for the running [`CACHE_VERSION`].
    pub fn load(cache_dir: &Path, root: &Path) -> Self {
        Self::load_with_version(cache_dir, root, CACHE_VERSION)
    }

    /// [`DiskMetricsCache::load`] from [`StoragePaths::cache_dir`].
    pub fn for_storage(paths: &StoragePaths, root: &Path) -> Self {
        Self::load(&paths.cache_dir, root)
    }

    /// Loads entries written by ci-core `version`; anything else (missing file, corrupted
    /// JSON, another version) yields an empty cache.
    pub fn load_with_version(cache_dir: &Path, root: &Path, version: &str) -> Self {
        let path = cache_dir.join(project_hash(root)).join(METRICS_CACHE_FILE);
        let entries = fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<DiskFile>(&raw).ok())
            .filter(|file| file.ci_core_version == version)
            .map(|file| {
                file.entries
                    .into_iter()
                    .filter(|(_, e)| e.ci_core_version == version)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            path,
            root: root.to_path_buf(),
            version: version.to_string(),
            entries,
            touched: BTreeSet::new(),
            dirty: false,
        }
    }

    /// Location of the cache file (outside the project tree).
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The stored entry of a project-relative path, unvalidated.
    pub fn entry(&self, rel: &str) -> Option<&CachedFileEntry> {
        self.entries.get(rel)
    }

    fn get(&mut self, rel: &str) -> Option<CachedFileEntry> {
        self.touched.insert(rel.to_string());
        self.entries.get(rel).cloned()
    }

    fn put(&mut self, rel: &str, mut entry: CachedFileEntry) {
        entry.ci_core_version = self.version.clone();
        self.touched.insert(rel.to_string());
        self.entries.insert(rel.to_string(), entry);
        self.dirty = true;
    }

    /// Writes the cache atomically (temp file + rename) when it changed, dropping entries of
    /// files that are neither used by this run nor present on disk any more.
    pub fn save(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let (root, touched) = (&self.root, &self.touched);
        self.entries
            .retain(|rel, _| touched.contains(rel) || root.join(rel).is_file());
        let dir = self
            .path
            .parent()
            .context("metrics cache path has no parent")?;
        fs::create_dir_all(dir)
            .with_context(|| format!("Failed to create metrics cache dir {}", dir.display()))?;
        let file = DiskFile {
            ci_core_version: self.version.clone(),
            entries: std::mem::take(&mut self.entries),
        };
        let json = serde_json::to_vec(&file);
        self.entries = file.entries;
        let mut json = json?;
        json.push(b'\n');
        let tmp = dir.join(format!(
            ".{METRICS_CACHE_FILE}.tmp-{}-{}",
            std::process::id(),
            now_nanos()
        ));
        let written = fs::write(&tmp, &json).and_then(|()| fs::rename(&tmp, &self.path));
        if let Err(err) = written {
            let _ = fs::remove_file(&tmp);
            return Err(err)
                .with_context(|| format!("Failed to write metrics cache {}", self.path.display()));
        }
        self.dirty = false;
        Ok(())
    }
}

/// Process-wide memo by absolute path (same validation as the disk cache).
fn process_memo() -> &'static Mutex<HashMap<PathBuf, CachedFileEntry>> {
    static MEMO: OnceLock<Mutex<HashMap<PathBuf, CachedFileEntry>>> = OnceLock::new();
    MEMO.get_or_init(Default::default)
}

/// Content of a file read during a run, with its SHA-256.
#[derive(Clone)]
struct Content {
    bytes: Arc<[u8]>,
    sha256_hex: Arc<str>,
}

/// Metrics of the files of one analysis run, keyed by project-relative path. `Sync`, so the
/// parallel tokenizer threads share it.
///
/// File contents read during the run are kept until [`AnalyzedFileCache::release_contents`],
/// so lines, BPE tokens and symbols requested at different stages come from one disk read.
pub struct AnalyzedFileCache {
    root: PathBuf,
    run: Mutex<HashMap<String, CachedFileEntry>>,
    contents: Mutex<HashMap<String, Content>>,
    read_counts: Mutex<BTreeMap<String, usize>>,
    /// Language of each file without an extension, so its header is read once a run.
    langs: Mutex<HashMap<String, String>>,
    disk: Option<Mutex<DiskMetricsCache>>,
}

impl std::fmt::Debug for AnalyzedFileCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalyzedFileCache")
            .field("root", &self.root)
            .field("files", &self.run.lock().map_or(0, |r| r.len()))
            .field(
                "disk",
                &self
                    .disk
                    .as_ref()
                    .and_then(|d| d.lock().ok().map(|d| d.path.clone())),
            )
            .finish()
    }
}

impl AnalyzedFileCache {
    /// In-memory cache (plus the process memo) for the project at `root`.
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            run: Mutex::new(HashMap::new()),
            contents: Mutex::new(HashMap::new()),
            read_counts: Mutex::new(BTreeMap::new()),
            langs: Mutex::new(HashMap::new()),
            disk: None,
        }
    }

    /// The extension naming the language of `rel` as [`lang_ext`] has it, empty without one.
    /// The file system is touched only for a name without an extension, once per file.
    pub fn lang_ext(&self, rel: &str) -> String {
        let path = Path::new(rel);
        if path.extension().is_some() {
            return lang_ext(path).unwrap_or_default();
        }
        if let Some(known) = self.langs.lock().ok().and_then(|l| l.get(rel).cloned()) {
            return known;
        }
        let held = self.contents.lock().ok().and_then(|c| c.get(rel).cloned());
        let ext = match held {
            Some(content) => script_ext(path, &content.bytes).map(str::to_string),
            None => lang_ext(&self.root.join(rel)),
        }
        .unwrap_or_default();
        if let Ok(mut langs) = self.langs.lock() {
            langs.insert(rel.to_string(), ext.clone());
        }
        ext
    }

    /// Takes over the languages the scope walk already read.
    pub(crate) fn seed_langs(&self, known: &HashMap<String, String>) {
        if let Ok(mut langs) = self.langs.lock() {
            langs.extend(known.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }

    /// Files whose language came from their header, sorted.
    #[cfg(test)]
    pub(crate) fn headed(&self) -> Vec<String> {
        let mut files: Vec<String> = self.langs.lock().unwrap().keys().cloned().collect();
        files.sort();
        files
    }

    /// Drops the file contents held for the run (the metrics stay).
    pub fn release_contents(&self) {
        if let Ok(mut contents) = self.contents.lock() {
            contents.clear();
            contents.shrink_to_fit();
        }
    }

    /// How many times each file was read from disk by this cache.
    pub fn read_counts(&self) -> BTreeMap<String, usize> {
        self.read_counts
            .lock()
            .map_or_else(|_| BTreeMap::new(), |c| c.clone())
    }

    /// The run's content of `rel` (`slot` memoizes it for one `get`), reading it at most once.
    fn content(&self, slot: &mut Option<Content>, rel: &str, abs: &Path) -> Option<Content> {
        if slot.is_none() {
            *slot = self.contents.lock().ok().and_then(|c| c.get(rel).cloned());
        }
        if slot.is_none() {
            let bytes: Arc<[u8]> = fs::read(abs).ok()?.into();
            if let Ok(mut counts) = self.read_counts.lock() {
                *counts.entry(rel.to_string()).or_default() += 1;
            }
            let content = Content {
                sha256_hex: sha256_hex(&bytes).into(),
                bytes,
            };
            if let Ok(mut contents) = self.contents.lock() {
                contents.insert(rel.to_string(), content.clone());
            }
            *slot = Some(content);
        }
        slot.clone()
    }

    /// Cache backed by a persistent [`DiskMetricsCache`]; call [`AnalyzedFileCache::save`].
    pub fn with_disk(root: &Path, disk: DiskMetricsCache) -> Self {
        Self {
            disk: Some(Mutex::new(disk)),
            ..Self::new(root)
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Always-computed metrics of `rel` (lines, binary flag, fast token estimate).
    pub fn metrics(&self, rel: &str) -> FileMetrics {
        self.get(rel, Need::default())
    }

    pub fn lines(&self, rel: &str) -> usize {
        self.metrics(rel).lines
    }

    /// `estimate_tokens_fast` of a non-binary UTF-8 file, `0` otherwise.
    pub fn fast_tokens(&self, rel: &str) -> usize {
        self.metrics(rel).fast_tokens
    }

    /// BPE tokens of `rel` (`0` for binary, non-UTF-8 or unreadable files).
    pub fn bpe_tokens(&self, rel: &str) -> usize {
        let need = Need {
            bpe: true,
            ..Need::default()
        };
        self.get(rel, need).bpe_tokens.unwrap_or(0)
    }

    /// Digest of the public symbols of `rel` (empty without any or when unreadable).
    pub fn symbols_digest(&self, rel: &str) -> String {
        let need = Need {
            digest: true,
            ..Need::default()
        };
        self.get(rel, need).symbols_digest.unwrap_or_default()
    }

    /// Computes the BPE tokens of `rel` and, with `digest`, its symbols digest in one pass.
    pub(crate) fn prefetch(&self, rel: &str, digest: bool) {
        let need = Need {
            bpe: true,
            symbols: None,
            digest,
        };
        self.get(rel, need);
    }

    /// Whether this run already holds what [`AnalyzedFileCache::prefetch`] computes.
    pub(crate) fn is_prefetched(&self, rel: &str, digest: bool) -> bool {
        let need = Need {
            bpe: true,
            symbols: None,
            digest,
        };
        self.run
            .lock()
            .is_ok_and(|run| run.get(rel).is_some_and(|e| e.metrics.satisfies(need)))
    }

    /// Symbols of `rel` (empty when unreadable).
    pub fn symbols(&self, rel: &str, deep: bool) -> Vec<String> {
        let need = Need {
            symbols: Some(deep),
            ..Need::default()
        };
        self.get(rel, need)
            .symbols_slot(deep)
            .take()
            .unwrap_or_default()
    }

    /// Every BPE token count known to this run, by project-relative path.
    pub fn token_map(&self) -> BTreeMap<String, usize> {
        self.run.lock().map_or_else(
            |_| BTreeMap::new(),
            |run| {
                run.iter()
                    .filter_map(|(rel, e)| e.metrics.bpe_tokens.map(|t| (rel.clone(), t)))
                    .collect()
            },
        )
    }

    /// Persists the disk cache, if any.
    pub fn save(&self) -> Result<()> {
        match &self.disk {
            Some(disk) => disk
                .lock()
                .map_err(|_| anyhow::anyhow!("metrics cache lock poisoned"))?
                .save(),
            None => Ok(()),
        }
    }

    fn get(&self, rel: &str, need: Need) -> FileMetrics {
        let run_entry = self.run.lock().ok().and_then(|r| r.get(rel).cloned());
        if let Some(e) = &run_entry {
            if e.metrics.satisfies(need) {
                return e.metrics.clone();
            }
        }
        let abs = self.root.join(rel);
        let Ok(meta) = fs::metadata(&abs) else {
            return FileMetrics::unreadable(rel);
        };
        let len = meta.len();
        let modified = meta.modified().map_or(0, nanos_since_epoch);
        let mut content: Option<Content> = None;
        let mut entry = run_entry;
        let mut changed = false;

        // Memo and disk may already hold the missing metrics, also for a file this run has
        // seen: merge every candidate that is valid for the current content.
        let memo = process_memo()
            .lock()
            .ok()
            .and_then(|m| m.get(&abs).cloned());
        let disk = self
            .disk
            .as_ref()
            .and_then(|d| d.lock().ok().and_then(|mut d| d.get(rel)));
        // A disk cache missing (or holding a stale) entry is refreshed below.
        changed |=
            self.disk.is_some() && !disk.as_ref().is_some_and(|d| d.matches_stat(len, modified));
        for cand in [memo, disk].into_iter().flatten() {
            if !cand.matches_stat(len, modified) {
                continue;
            }
            if !cand.trusted_without_read() {
                let Some(c) = self.content(&mut content, rel, &abs) else {
                    continue;
                };
                if *c.sha256_hex != cand.sha256_hex {
                    continue;
                }
                changed = true;
            }
            match &mut entry {
                None => entry = Some(cand),
                Some(e) if e.sha256_hex == cand.sha256_hex => e.metrics.merge_missing(cand.metrics),
                Some(_) => {}
            }
        }

        let satisfied = entry.as_ref().is_some_and(|e| e.metrics.satisfies(need));
        if !satisfied {
            let Some(c) = self.content(&mut content, rel, &abs) else {
                return FileMetrics::unreadable(rel);
            };
            let mut e = match entry.take() {
                Some(e) if e.sha256_hex == *c.sha256_hex => e,
                _ => CachedFileEntry {
                    len,
                    modified_nanos: modified,
                    sha256_hex: c.sha256_hex.to_string(),
                    ci_core_version: CACHE_VERSION.to_string(),
                    recorded_nanos: 0,
                    metrics: FileMetrics::from_bytes(rel, &c.bytes),
                },
            };
            e.metrics
                .fill(rel, std::str::from_utf8(&c.bytes).ok(), need);
            entry = Some(e);
            changed = true;
        }
        let Some(mut entry) = entry else {
            return FileMetrics::unreadable(rel);
        };
        if changed {
            entry.recorded_nanos = now_nanos();
            if let Ok(mut memo) = process_memo().lock() {
                memo.insert(abs, entry.clone());
            }
            if let Some(disk) = &self.disk {
                if let Ok(mut d) = disk.lock() {
                    d.put(rel, entry.clone());
                }
            }
        }
        let metrics = entry.metrics.clone();
        if let Ok(mut run) = self.run.lock() {
            run.insert(rel.to_string(), entry);
        }
        metrics
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::count_tokens;
    use std::fs;

    #[test]
    fn the_shebang_of_a_file_is_read_once() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("tool"), "#!/bin/sh\n").unwrap();
        let cache = AnalyzedFileCache::new(tmp.path());
        assert_eq!(cache.lang_ext("tool"), "sh");
        fs::remove_file(tmp.path().join("tool")).unwrap();
        assert_eq!(cache.lang_ext("tool"), "sh");
        assert_eq!(cache.lang_ext("gone.rs"), "rs");
        assert_eq!(cache.headed(), ["tool"]);
    }

    #[test]
    fn disk_metrics_cache_lives_outside_repo_and_invalidates_on_content_change() {
        let repo = tempfile::tempdir().unwrap();
        let cache_dir = tempfile::tempdir().unwrap();
        let root = repo.path();
        fs::create_dir_all(root.join("src")).unwrap();
        let original = "pub fn alpha() {}\n";
        fs::write(root.join("src/lib.rs"), original).unwrap();

        let disk = DiskMetricsCache::load(cache_dir.path(), root);
        let expected = cache_dir
            .path()
            .join(project_hash(root))
            .join("metrics_v2.json");
        assert_eq!(disk.path(), expected.as_path());
        assert!(!disk.path().starts_with(root));

        let cache = AnalyzedFileCache::with_disk(root, disk);
        assert_eq!(cache.lines("src/lib.rs"), 1);
        assert_eq!(cache.bpe_tokens("src/lib.rs"), count_tokens(original));
        assert!(cache
            .symbols("src/lib.rs", false)
            .iter()
            .any(|s| s.contains("alpha")));
        assert_eq!(
            cache.token_map().get("src/lib.rs"),
            Some(&count_tokens(original))
        );
        cache.save().unwrap();
        assert!(expected.is_file(), "cache file must be written");
        assert!(fs::read(&expected).unwrap().ends_with(b"\n"));
        let repo_entries: Vec<_> = walkdir_files(root);
        assert_eq!(repo_entries, vec!["src/lib.rs".to_string()]);

        let reloaded = DiskMetricsCache::load(cache_dir.path(), root);
        let entry = reloaded.entry("src/lib.rs").expect("persisted entry");
        assert_eq!(entry.ci_core_version, CACHE_VERSION);
        assert_eq!(entry.len, original.len() as u64);
        assert_eq!(entry.metrics.bpe_tokens, Some(count_tokens(original)));

        // Same length, same mtime, different content: the fresh entry is verified by SHA-256.
        let path = root.join("src/lib.rs");
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        let changed = "pub fn omega() {}\n";
        assert_eq!(changed.len(), original.len());
        fs::write(&path, changed).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);
        let cache = AnalyzedFileCache::with_disk(root, reloaded);
        let symbols = cache.symbols("src/lib.rs", false);
        assert!(symbols.iter().any(|s| s.contains("omega")), "{symbols:?}");
        assert!(!symbols.iter().any(|s| s.contains("alpha")), "{symbols:?}");
        assert_eq!(cache.bpe_tokens("src/lib.rs"), count_tokens(changed));
        cache.save().unwrap();
        let reloaded = DiskMetricsCache::load(cache_dir.path(), root);
        assert_eq!(
            reloaded.entry("src/lib.rs").unwrap().sha256_hex,
            sha256_hex(changed.as_bytes())
        );

        // Another ci-core version invalidates the whole file.
        let other = DiskMetricsCache::load_with_version(cache_dir.path(), root, "0.0.0-other");
        assert!(other.is_empty());

        // So does a file keyed by the package version alone: the analysis code may differ.
        let plain = DiskMetricsCache::load_with_version(cache_dir.path(), root, crate::VERSION);
        let plain = AnalyzedFileCache::with_disk(root, plain);
        assert_eq!(plain.lines("src/lib.rs"), 1);
        plain.save().unwrap();
        assert!(DiskMetricsCache::load(cache_dir.path(), root).is_empty());

        // A corrupted file is a cache miss, never an error.
        fs::write(&expected, "{not json").unwrap();
        assert!(DiskMetricsCache::load(cache_dir.path(), root).is_empty());
        let cache =
            AnalyzedFileCache::with_disk(root, DiskMetricsCache::load(cache_dir.path(), root));
        assert_eq!(cache.lines("src/lib.rs"), 1);
        cache.save().unwrap();
        assert!(DiskMetricsCache::load(cache_dir.path(), root)
            .entry("src/lib.rs")
            .is_some());
        let leftovers: Vec<_> = fs::read_dir(expected.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            leftovers,
            vec!["metrics_v2.json".to_string()],
            "atomic write leaves no tmp"
        );
    }

    fn digest_of(name: &str, source: &str) -> String {
        let repo = tempfile::tempdir().unwrap();
        fs::write(repo.path().join(name), source).unwrap();
        AnalyzedFileCache::new(repo.path()).symbols_digest(name)
    }

    #[test]
    fn symbols_digest_moves_only_with_public_declarations() {
        const GO_RECEIVER: &str =
            "type ID string\n\nfunc (i ID) Name(a int) string {\n\treturn \"x\"\n}\n";
        const TS_CONST: &str = "export const LIMIT: number = 5\n\n// note\nfunction hidden(a: number) {\n  return a\n}\n";
        const TS_CLASS: &str = "export class A {\n  run(a: number): void {\n    go(a)\n  }\n}\n";
        const TS_ARROW: &str = "export const f = (a: number) => a + 1\n";
        const TS_LIST: &str = "function a() {}\nfunction b() {}\nexport { a };\n";
        const TS_FROM: &str = "export {\n  a,\n  b,\n} from './c'\nexport * from './d'\n";
        const PY: &str =
            "def f(a):  # note\n    return a\n\nclass _H:\n    def run(self):\n        pass\n";
        const PY_CLASS: &str =
            "def one(): return 1\nclass A:\n    def __init__(self):  # note\n        pass\n";
        const PY_STRING: &str =
            "def f():\n    x = \"\"\"\nselect 1\n\"\"\"\n    def inner(a):\n        return a\n";
        const JAVA: &str = "public class A {\n    public int x = 1; // note\n    public void run() {\n        go(new Runnable() {\n            public void call(int a) {\n            }\n        });\n    }\n}\n";
        const CS: &str =
            "public class A\n{\n    private int y = 1;\n    public int X() => Compute(1);\n}\n";
        const KT: &str = "fun a(): Int = 1 // note\nprivate fun b(x: Int) {\n}\nfun c() {\n    fun inner(x: Int) {\n    }\n}\n";
        const BSL: &str =
            "// Function V() Export\nFunction W(A) Export // note\n    Return 1;\nEndFunction\n";
        const RS: &str = "pub fn a(\n    x: u8,\n) -> u8 {\n    x\n}\npub const S: &str = \"one\ntwo\";\nfn hidden() {}\ntrait P {\n    fn p(&self);\n}\n";
        const RS_TWO_NEW: &str = "pub struct A;\npub struct B;\nimpl A { pub fn new() -> Self { A } }\nimpl B { pub fn new() -> Self { B } }\n";
        const TS_MEMBERS: &str = "export interface A {\n  run: string\n}\nexport type P = { size: number }\nexport enum E { Red, Blue = 7 }\nexport class B {\n  static LIMIT = 1\n  private hid = 2\n}\nconst local = 4\n";
        const TS_EXPORTS: &str = "const a = 1\nfunction run(x: number) {}\nexport { a as b }\nexports.LIMIT = 5\nmodule.exports = { run }\n";
        const TSX: &str = "export interface P {\n  title: string\n}\nfunction Run(p: P) {\n  return <a>{1}</a>\n}\nexport { Run }\n";
        const JAVA_MEMBERS: &str = "public class A {\n    public static final int RUN = 1;\n    protected int size;\n    private int hid = 2;\n    public enum E { RED, BLUE }\n}\n";
        const CS_MEMBERS: &str = "public class A\n{\n    public const int Run = 1;\n    public string Name { get; set; } = \"a\";\n    public int Total => Sum(4);\n    private int hid = 2;\n}\n";
        const GO_MEMBERS: &str = "package p\n\nconst Run = 1\n\ntype T struct {\n\tSize int\n\thid int\n}\n\ntype I interface {\n\tDo(a int) error\n}\n";
        const KT_MEMBERS: &str = "val run: Int = 1\nprivate val hid = 2\nenum class E { RED, BLUE }\nclass A(val size: Int) {\n    fun go(x: Int = 1): Int = x\n}\n";
        const PY_MEMBERS: &str = "RUN = 1\n_hid = 2\nclass A:\n    size: int = 3\n";
        const RS_MEMBERS: &str = "pub const LIMIT: u8 = 1;\npub static SEEN: u8 = 2;\npub struct S {\n    pub size: u8,\n    hid: u8,\n}\npub enum E {\n    Red,\n    Blue = 7,\n}\npub use a::run;\n#[cfg(test)]\npub mod t {\n    pub fn probe() {}\n}\n#[cfg(all(unix, test))]\npub const ONLY: u8 = 3;\n";
        const BSL_MEMBERS: &str = "Перем Run Экспорт;\nПерем Hid;\n";
        let many: String = (0..40).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
        let late = format!(
            "{}{}def tail(a):\n    pass\n",
            "def f():\n    pass\n".repeat(12),
            "\n".repeat(200)
        );

        // (file, source, edited text, replacement, whether the digest changes)
        let cases: &[(&str, &str, &str, &str, bool)] = &[
            ("a.rs", "pub const A: &str = \"\nabc\n\";\npub fn g(size: u8) {}\n", "size: u8", "size: u16", true),
            ("a.rs", "pub const A: &str = \"\nabc\n\";\npub fn g(size: u8) {}\n", "abc", "abd", false),
            ("a.ts", "interface Foo {\n  size: number\n}\nexport { type Foo }\nexport function h() {}\n", "size", "width", true),
            ("a.ts", "interface Foo {\n  size: number\n}\nexport { type Foo as G }\n", "size", "width", true),
            ("a.ts", "declare global {\n  namespace Express {\n    export interface Request {\n      user: string\n    }\n  }\n}\n", "user", "name", true),
            ("a.ts", "declare module 'x' {\n  namespace Express {\n    export interface Request {\n      user: string\n    }\n  }\n}\n", "user", "name", true),
            ("a.ts", "declare module 'x' {\n  namespace M {\n    export const Red: number\n  }\n}\n", "Red", "Blue", true),
            ("a.ts", "namespace N {\n  export const Red = 1\n}\nexport = N\n", "Red", "Blue", true),
            ("a.ts", "type A =\n  | { a: string }\n  | { b: string }\nexport type { A }\n", "b:", "c:", true),
            ("a.ts", "type A =\n  | { a: string }\n  | { b: string }\nexport { A }\n", "b:", "c:", true),
            ("a.ts", "type A =\n  | { a: string }\n  | { b: string }\nexport default A\n", "b:", "c:", true),
            ("a.ts", "type A =\n  | { a: string }\n  | { b: string }\nexport function g() {}\n", "b:", "c:", false),
            ("a.go", GO_RECEIVER, "a int", "a, b int", true),
            ("a.go", GO_RECEIVER, "\"x\"", "\"y\"", false),
            (
                "a.go",
                "type ID string\n\n// note\nfunc helper(a int) int {\n\treturn a\n}\n",
                "// note",
                "// other",
                false,
            ),
            (
                "a.go",
                "type ID string\n\nfunc helper(a int) int {\n\treturn a\n}\n",
                "a int",
                "a, b int",
                false,
            ),
            ("a.ts", TS_CONST, "LIMIT", "CAP", true),
            ("a.ts", TS_CONST, ": number =", ": string =", true),
            ("a.ts", TS_CONST, "= 5", "= 6", false),
            ("a.ts", TS_CONST, "// note", "// other", false),
            (
                "a.ts",
                TS_CONST,
                "hidden(a: number)",
                "hidden(b: number)",
                false,
            ),
            (
                "a.ts",
                "export const L = 5; // note\n",
                "note",
                "other",
                false,
            ),
            (
                "a.ts",
                "export const h: (a: string) => void = noop;\n",
                "=> void",
                "=> boolean",
                true,
            ),
            (
                "a.ts",
                "export const C = memo((props: P) => {\n  go()\n})\n",
                "props: P",
                "props: Q",
                true,
            ),
            (
                "a.ts",
                "export * from './b'\nconst x = 1\n",
                "x = 1",
                "x = 2",
                false,
            ),
            (
                "a.ts",
                "/*\nexport function doc(a) {\n*/\nexport function real(a: number) {\n}\n",
                "doc(a)",
                "doc(b)",
                false,
            ),
            ("a.ts", TS_CLASS, "a: number", "a: string", true),
            ("a.ts", TS_CLASS, "go(a)", "go(a + 1)", false),
            ("a.ts", TS_ARROW, "a: number", "a: string", true),
            ("a.ts", TS_ARROW, "a + 1", "a + 2", false),
            ("a.ts", TS_LIST, "export { a }", "export { a, b }", true),
            ("a.ts", TS_FROM, "  b,\n", "  c,\n", true),
            ("a.ts", TS_FROM, "'./d'", "'./e'", true),
            ("a.ts", "export default f(1);\n", "f(1)", "f(2)", false),
            (
                "a.ts",
                "export default function f(a) {}\n",
                "(a)",
                "(b)",
                true,
            ),
            ("a.py", PY, "# note", "# other", false),
            ("a.py", PY, "f(a)", "f(a, b)", true),
            ("a.py", PY, "run(self)", "run(self, x)", false),
            ("a.py", PY, "_H", "_I", false),
            ("a.py", "def f(): return 1\n", "return 1", "return 2", false),
            (
                "a.py",
                PY_CLASS,
                "__init__(self)",
                "__init__(self, x)",
                true,
            ),
            ("a.py", PY_CLASS, "# note", "# other", false),
            ("a.py", PY_STRING, "inner(a)", "inner(b)", false),
            (
                "a.py",
                "\"\"\"\nclass of things:\n\"\"\"\ndef f():\n    pass\n",
                "of things",
                "of stuff",
                false,
            ),
            ("a.py", late.as_str(), "tail(a)", "tail(a, b)", true),
            ("A.java", JAVA, "run()", "run(int a)", true),
            ("A.java", JAVA, "call(int a)", "call(int b)", false),
            ("A.java", JAVA, "// note", "// other", false),
            ("A.java", "class Helper {\n}\n", "Helper", "Helper2", false),
            (
                "A.java",
                "public interface A {\n    void run(int a);\n}\n",
                "int a",
                "int b",
                true,
            ),
            ("A.cs", CS, "X()", "X(int z)", true),
            ("A.cs", CS, "Compute(1)", "Compute(2)", false),
            ("A.cs", CS, "y = 1", "y = 2", false),
            (
                "A.cs",
                "public class A {\n    public int X() =>\n        Compute(1);\n}\n",
                "Compute(1)",
                "Compute(2)",
                false,
            ),
            ("A.kt", KT, "a(): Int", "a(): Long", true),
            ("A.kt", KT, "= 1", "= 2", false),
            ("A.kt", KT, "note", "other", false),
            ("A.kt", KT, "b(x", "b(y", false),
            ("A.kt", KT, "inner(x", "inner(y", false),
            ("A.bsl", BSL, "W(A)", "W(B)", true),
            ("A.bsl", BSL, "V()", "Z()", false),
            ("A.bsl", BSL, "note", "other", false),
            ("a.rs", many.as_str(), "f39()", "f39(x: u8)", true),
            ("a.rs", RS, "    x\n}", "    x + 1\n}", false),
            ("a.rs", RS, "hidden()", "hidden(y: u8)", false),
            ("a.rs", RS, "p(&self)", "q(&self)", false),
            (
                "a.rs",
                RS_TWO_NEW,
                "impl B { pub fn new() -> Self { B } }\n",
                "",
                true,
            ),
            (
                "a.rs",
                "pub struct S;\nimpl S {\n    pub fn m(&self) {}\n}\n",
                "&self",
                "&mut self",
                true,
            ),
            (
                "a.rs",
                "pub trait T {\n    /// note\n    fn a(&self) {}\n}\n",
                "note",
                "other",
                false,
            ),
            ("a.ts", TS_MEMBERS, "run: string", "ran: string", true),
            ("a.ts", TS_MEMBERS, "  run: string\n", "", true),
            ("a.ts", TS_MEMBERS, "size", "width", true),
            ("a.ts", TS_MEMBERS, "Red,", "Red, Green,", true),
            ("a.ts", TS_MEMBERS, "LIMIT = 1", "LIMIT = 9", false),
            ("a.ts", TS_MEMBERS, "Blue = 7", "Blue = 8", false),
            ("a.ts", TS_MEMBERS, "hid", "hod", false),
            ("a.ts", TS_MEMBERS, "local", "locale", false),
            ("a.ts", TS_EXPORTS, "x: number", "x: string", true),
            ("a.ts", TS_EXPORTS, "exports.LIMIT", "exports.CAP", true),
            ("a.ts", TS_EXPORTS, "{ run }", "{ walk }", true),
            ("a.ts", TS_EXPORTS, "a = 1", "a = 2", false),
            (
                "a.js",
                "function run(a) {}\nexport default run\n",
                "(a)",
                "(b)",
                true,
            ),
            (
                "a.js",
                "exports.run = run\nfunction run(a) {\n  return 1\n}\n",
                "(a)",
                "(b)",
                true,
            ),
            (
                "a.js",
                "exports.run = run\nfunction run(a) {\n  return 1\n}\n",
                "return 1",
                "return 2",
                false,
            ),
            ("a.tsx", TSX, "title", "name", true),
            ("a.tsx", TSX, "p: P", "p: Q", true),
            ("a.tsx", TSX, "{1}", "{2}", false),
            ("A.java", JAVA_MEMBERS, "RUN", "RAN", true),
            (
                "A.java",
                JAVA_MEMBERS,
                "    protected int size;\n",
                "",
                true,
            ),
            ("A.java", JAVA_MEMBERS, "RED,", "RED, NEW,", true),
            ("A.java", JAVA_MEMBERS, "RUN = 1", "RUN = 9", false),
            ("A.java", JAVA_MEMBERS, "hid", "hod", false),
            ("A.cs", CS_MEMBERS, "Name", "Title", true),
            (
                "A.cs",
                CS_MEMBERS,
                "    private",
                "    public int More;\n    private",
                true,
            ),
            ("A.cs", CS_MEMBERS, "Run = 1", "Run = 9", false),
            ("A.cs", CS_MEMBERS, "\"a\"", "\"b\"", false),
            ("A.cs", CS_MEMBERS, "Sum(4)", "Sum(5)", false),
            ("a.go", GO_MEMBERS, "Run", "Ran", true),
            ("a.go", GO_MEMBERS, "Size", "Len", true),
            ("a.go", GO_MEMBERS, "Do(", "Did(", true),
            ("a.go", GO_MEMBERS, "Run = 1", "Run = 9", false),
            ("a.go", GO_MEMBERS, "hid", "hod", false),
            ("A.kt", KT_MEMBERS, "run", "ran", true),
            ("A.kt", KT_MEMBERS, "size", "width", true),
            ("A.kt", KT_MEMBERS, "RED, ", "", true),
            ("A.kt", KT_MEMBERS, "Int = 1\n", "Int = 9\n", false),
            ("A.kt", KT_MEMBERS, "hid", "hod", false),
            ("A.kt", KT_MEMBERS, "= x", "= x + 1", false),
            ("a.py", PY_MEMBERS, "RUN", "RAN", true),
            ("a.py", PY_MEMBERS, "size", "width", true),
            ("a.py", PY_MEMBERS, "RUN = 1", "RUN = 9", false),
            ("a.py", PY_MEMBERS, "_hid", "_hod", false),
            ("a.rs", RS_MEMBERS, "size", "width", true),
            ("a.rs", RS_MEMBERS, "Red,", "Green,", true),
            ("a.rs", RS_MEMBERS, "a::run", "a::stop", true),
            ("a.rs", RS_MEMBERS, "SEEN", "SAW", true),
            ("a.rs", RS_MEMBERS, "= 1;", "= 9;", false),
            ("a.rs", RS_MEMBERS, "= 2;", "= 9;", false),
            ("a.rs", RS_MEMBERS, "Blue = 7", "Blue = 8", false),
            ("a.rs", RS_MEMBERS, "hid", "hod", false),
            ("a.rs", RS_MEMBERS, "probe", "probe2", false),
            ("a.rs", RS_MEMBERS, "ONLY", "SOLE", false),
            ("a.bsl", BSL_MEMBERS, "Run", "Ran", true),
            ("a.bsl", BSL_MEMBERS, "Hid", "Hod", false),
            (
                "A.java",
                "public @interface Run {\n    int Limit = 1;\n}\n",
                "Limit",
                "Cap",
                true,
            ),
            (
                "A.cs",
                "public class A\n#if NET\n    : B\n#endif\n{\n#region R\n    public int Run;\n}\n",
                "Run",
                "Ran",
                true,
            ),
            (
                "a.js",
                "function run(a) {}\nmodule.exports = run\n",
                "(a)",
                "(b)",
                true,
            ),
        ];
        let mut wrong = Vec::new();
        for (file, source, from, to, moves) in cases {
            assert!(source.contains(from), "{file}: {from}");
            let base = digest_of(file, source);
            let edited = digest_of(file, &source.replacen(from, to, 1));
            if (base != edited) != *moves {
                wrong.push(format!("{file}: {from} -> {to}"));
            }
            let crlf = digest_of(file, &source.replace('\n', "\r\n"));
            assert_eq!(base, crlf, "{file}: CRLF");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(digest_of("a.rs", RS).len(), 64);
        assert_eq!(digest_of("a.sh", "export FOO=1\necho hello\n"), "");
        assert_eq!(
            digest_of("a.rs", "pub fn a() {}\npub fn b() {}\n"),
            digest_of("a.rs", "pub fn b() {}\npub fn a() {}\n"),
            "reordering"
        );
    }

    #[test]
    fn analyzed_file_cache_reads_each_file_once_per_run() {
        let repo = tempfile::tempdir().unwrap();
        let cache_dir = tempfile::tempdir().unwrap();
        let root = repo.path();
        let text = "pub fn one() {}\npub fn two() -> u8 { 2 }\n";
        fs::write(root.join("a.rs"), text).unwrap();
        fs::write(root.join("b.rs"), text).unwrap();

        let cache =
            AnalyzedFileCache::with_disk(root, DiskMetricsCache::load(cache_dir.path(), root));
        for rel in ["a.rs", "b.rs"] {
            assert_eq!(cache.lines(rel), 2);
            assert!(cache.fast_tokens(rel) > 0);
            assert_eq!(cache.bpe_tokens(rel), count_tokens(text));
            assert!(!cache.symbols(rel, false).is_empty());
            assert!(!cache.symbols(rel, true).is_empty());
        }
        let expected: BTreeMap<String, usize> =
            [("a.rs".to_string(), 1), ("b.rs".to_string(), 1)].into();
        assert_eq!(
            cache.read_counts(),
            expected,
            "one disk read per file per run"
        );

        // Metrics survive releasing the contents; nothing is read again for them.
        cache.release_contents();
        assert_eq!(cache.bpe_tokens("a.rs"), count_tokens(text));
        assert_eq!(cache.lines("b.rs"), 2);
        assert_eq!(cache.read_counts(), expected);
        cache.save().unwrap();

        // A new run whose run map lacks a metric merges it from memo/disk (M-6) and, for a
        // fresh file, verifies the hash with a single read.
        let next =
            AnalyzedFileCache::with_disk(root, DiskMetricsCache::load(cache_dir.path(), root));
        assert_eq!(next.lines("a.rs"), 2);
        assert_eq!(next.bpe_tokens("a.rs"), count_tokens(text));
        assert!(!next.symbols("a.rs", true).is_empty());
        assert_eq!(next.read_counts().get("a.rs"), Some(&1));
    }

    fn walkdir_files(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(
                        p.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        out.sort();
        out
    }
}
