use crate::analysis::recover::project_file_in_conflict;
use crate::analysis::subsystems::GENERATED_SUMMARY_PREFIXES;
use crate::analysis::types::NameSource;
use crate::analysis::ProjectAnalysis;
use crate::config::StorageMode;
use crate::git::{GitBackend, RepoGitSnapshot, SystemGitBackend};
use crate::openviking::{CardFreshness, CardFrontmatter, CardGeneratedBy, CardSource, OkfCard};
use crate::storage::{
    has_conflict_markers, normalize_line_endings, now_rfc3339, safe_join, DriftReport,
    GeneratorStamp, L0Index, ProjectCommands, SubsystemFile, SubsystemInfo, SummarySource,
    CURRENT_L0_SCHEMA_VERSION,
};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Options for [`generate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct GenerateOptions {
    /// Overwrite an existing knowledge base.
    pub force: bool,
    /// Validate only; write nothing.
    pub dry_run: bool,
    /// Create or refresh the navigation section of the repo's `AGENTS.md`, worded for this
    /// storage mode; `None` leaves `AGENTS.md` alone.
    pub agents_md: Option<StorageMode>,
}

/// Writes `content` to `path` only when the bytes differ (creating parent directories).
/// Returns whether the file was written.
fn write_if_changed(path: &Path, content: &str) -> Result<bool> {
    if fs::read(path).ok().as_deref() == Some(content.as_bytes()) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("Не удалось создать {:?}", parent))?;
    }
    fs::write(path, content).with_context(|| format!("Не удалось записать {:?}", path))?;
    Ok(true)
}

/// Directory (or single file) a subsystem's L1 card tracks in Git: the common parent of its
/// files, the file itself for single-file subsystems, else the subsystem id.
fn subsystem_directory(sub: &SubsystemInfo) -> String {
    let paths: Vec<String> = if sub.files.is_empty() {
        sub.key_files.iter().map(|p| p.replace('\\', "/")).collect()
    } else {
        sub.files
            .iter()
            .map(|f| f.path.replace('\\', "/"))
            .collect()
    };
    let Some(first) = paths.first() else {
        return sub.id.clone();
    };
    if paths.len() == 1 {
        return first.clone();
    }
    let mut common: Vec<&str> = first.split('/').collect();
    common.pop();
    for p in &paths[1..] {
        let parts: Vec<&str> = p.split('/').collect();
        let keep = common
            .iter()
            .zip(parts.iter().take(parts.len().saturating_sub(1)))
            .take_while(|(a, b)| a == b)
            .count();
        common.truncate(keep);
    }
    if common.is_empty() {
        ".".to_string()
    } else {
        common.join("/")
    }
}

/// `source` of a card for `directory` from per-path Git calls, used when no batched snapshot
/// is available: untracked files are not told apart. `None` outside Git.
fn git_source(root: &Path, directory: &str) -> Option<CardSource> {
    let git = SystemGitBackend::new();
    let commit_sha = git.head_commit(root).ok()?;
    let blob_sha = git.blob_sha(root, Path::new(directory)).ok()??;
    Some(CardSource {
        blob_sha,
        commit_sha,
        ..CardSource::default()
    })
}

/// L1 card texts read during one run, keyed by the card path: each card is read from disk
/// at most once (missing cards are not cached).
pub type CardCache = BTreeMap<String, String>;

/// Text of the card at `path`, read through `cache`.
fn cached_card<'a>(cache: &'a mut CardCache, path: &Path) -> Option<&'a str> {
    let key = path.to_string_lossy().into_owned();
    if !cache.contains_key(&key) {
        let text = fs::read_to_string(path).ok()?;
        cache.insert(key.clone(), text);
    }
    cache.get(&key).map(String::as_str)
}

/// Git state shared by every card written in one run: one batched [`RepoGitSnapshot`], built
/// the first time a card actually has to be written (`None` outside Git or when it could not
/// be built, falling back to per-card Git calls). Reading the knowledge base never needs it.
pub(crate) struct GitCtx {
    root: std::path::PathBuf,
    snapshot: std::cell::OnceCell<Option<RepoGitSnapshot>>,
}

impl GitCtx {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            snapshot: std::cell::OnceCell::new(),
        }
    }

    fn snapshot(&self) -> Option<&RepoGitSnapshot> {
        self.snapshot
            .get_or_init(|| SystemGitBackend::new().repo_snapshot(&self.root).ok())
            .as_ref()
    }

    /// Provenance `source` of a card for `directory`: the hash of its tracked content (files
    /// Git does not know never enter it, so drafts cannot change a committed card) and the
    /// current commit. `None` outside Git or on an unborn `HEAD`.
    fn source(&self, root: &Path, directory: &str) -> Option<CardSource> {
        match self.snapshot() {
            Some(snap) if snap.is_batched() => {
                if snap.unborn_head {
                    return None;
                }
                let dir = Path::new(directory);
                let blob_sha = match snap.tracked_dir_sha_for(root, dir).ok().flatten() {
                    Some(tracked) => tracked,
                    None => snap.blob_sha_for(root, dir).ok()??,
                };
                Some(CardSource {
                    blob_sha,
                    commit_sha: snap.head_commit.clone(),
                    ..CardSource::default()
                })
            }
            _ => git_source(root, directory),
        }
    }
}

fn file_list_sha(sub: &SubsystemInfo) -> String {
    let mut paths: Vec<&str> = sub.files.iter().map(|f| f.path.as_str()).collect();
    paths.extend(sub.key_files.iter().map(String::as_str));
    paths.sort_unstable();
    let mut hasher = Sha256::new();
    for p in paths {
        hasher.update(p.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

/// L1 card as an OpenViking OKF Sidecar: YAML frontmatter (`directory`, `source`, `generated_by`,
/// `freshness`) followed by the card body. Without `git_source` (outside Git) the blob is a
/// SHA-256 of the file list.
pub fn render_subsystem_card_okf(
    sub: &SubsystemInfo,
    analysis: &ProjectAnalysis,
    git_source: Option<CardSource>,
    role: &str,
    model: &str,
) -> String {
    let entries = sub.files.len().max(sub.key_files.len());
    let unsampled = sub.files.len() - shown_files(sub).len();
    let source = git_source.unwrap_or_else(|| CardSource {
        kind: "fs".to_string(),
        blob_sha: file_list_sha(sub),
        ..CardSource::default()
    });
    let frontmatter = CardFrontmatter {
        directory: subsystem_directory(sub),
        source,
        generated_by: CardGeneratedBy {
            component: "context-init".to_string(),
            role: role.to_string(),
            model: model.to_string(),
        },
        freshness: CardFreshness {
            total_entries: entries,
            sampled_entries: entries - unsampled,
            unsampled_entries: unsampled,
            ..CardFreshness::default()
        },
    };
    OkfCard::new(frontmatter, render_subsystem_card(sub, analysis)).to_markdown()
}

/// Card for `sub` with `generated_by` reflecting where its summary came from: `agent`/`llm`
/// for those sources, `role` otherwise; the model is `summary_model` or `none`.
pub(crate) fn render_card_for(
    sub: &SubsystemInfo,
    analysis: &ProjectAnalysis,
    role: &str,
    git: &GitCtx,
) -> String {
    let source = git.source(&analysis.root_dir, &subsystem_directory(sub));
    let role = match sub.summary_source {
        SummarySource::Agent => "agent",
        SummarySource::Llm => "llm",
        SummarySource::Heuristic | SummarySource::Manual => role,
    };
    let model = sub.summary_model.as_deref().unwrap_or("none");
    render_subsystem_card_okf(sub, analysis, source, role, model)
}

/// Header fields (`# Подсистема: <name> (L1)`, the summary and the tags line) of a card body.
pub(crate) struct CardHeader {
    pub(crate) name: String,
    pub(crate) summary: String,
    pub(crate) tags: Vec<String>,
}

impl CardHeader {
    fn parse(body: &str) -> Option<Self> {
        let rest = body.strip_prefix("# Подсистема: ")?;
        let (title, rest) = rest.split_once("\n\n")?;
        let name = title.strip_suffix(" (L1)")?;
        let (summary, rest) = rest.split_once("\n\n> **Идентификатор:**")?;
        let tags = rest.split_once("> **Теги:** ")?.1.lines().next()?;
        Some(Self {
            name: name.to_string(),
            summary: summary.to_string(),
            tags: if tags.is_empty() {
                Vec::new()
            } else {
                tags.split(", ").map(str::to_string).collect()
            },
        })
    }

    fn apply(&self, sub: &SubsystemInfo) -> SubsystemInfo {
        SubsystemInfo {
            name: self.name.clone(),
            summary: self.summary.clone(),
            tags: self.tags.clone(),
            ..sub.clone()
        }
    }
}

/// Who wrote the L1 card on disk.
pub(crate) enum Ownership {
    /// Generator output (or no card yet): refreshed with the rest.
    Generated,
    /// Generator output except for the title, summary and tags, which belong to another
    /// version of the index (two LLM runs merged, a summary applied by another clone): the
    /// structure is refreshed and these three fields are kept as they are in the card.
    GeneratedWithHeader(CardHeader),
    /// Edited by hand or by an agent: never touched.
    Edited,
}

/// Classifies the card text `disk` against what the generator renders for each candidate
/// `(entry, analysis)`: the previous index entry, and the entry after the merge (a run
/// interrupted after writing the card and before the index leaves the card ahead of it).
pub(crate) fn classify_card(
    disk: Option<&str>,
    candidates: &[(&SubsystemInfo, &ProjectAnalysis)],
) -> Ownership {
    let Some(disk) = disk else {
        return Ownership::Generated;
    };
    let body = match OkfCard::parse(disk) {
        Ok(card) => normalize_line_endings(&card.body),
        Err(_) => normalize_line_endings(disk.trim()),
    };
    let body = body.trim();
    let render = |sub: &SubsystemInfo, analysis: &ProjectAnalysis| {
        normalize_line_endings(&render_subsystem_card(sub, analysis))
            .trim()
            .to_string()
    };
    if candidates
        .iter()
        .any(|(sub, analysis)| render(sub, analysis) == body)
    {
        return Ownership::Generated;
    }
    if let Some(header) = CardHeader::parse(body) {
        if candidates
            .iter()
            .any(|(sub, analysis)| render(&header.apply(sub), analysis) == body)
        {
            return Ownership::GeneratedWithHeader(header);
        }
    }
    Ownership::Edited
}

/// Whether the card at `card` is untouched generator output for `sub` (a missing card counts
/// as untouched).
fn card_is_pristine(
    card: &Path,
    sub: &SubsystemInfo,
    analysis: &ProjectAnalysis,
    cards: &mut CardCache,
) -> bool {
    !matches!(
        classify_card(cached_card(cards, card), &[(sub, analysis)]),
        Ownership::Edited
    )
}

/// Sorted file paths of a subsystem, for detecting a changed file set.
fn file_paths(sub: &SubsystemInfo) -> Vec<&str> {
    let mut paths: Vec<&str> = sub.files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    paths
}

/// Writes every `(path, content)` whose bytes differ, all-or-nothing per file: every
/// content goes to a temporary file in its target's directory first, and only when all
/// of them are written are they renamed over their targets, in order. A failure while
/// writing the temporaries leaves every target untouched; temporaries are always removed.
/// Put the file that commits the change (the index) last.
pub(crate) fn commit_files(files: &[(std::path::PathBuf, String)]) -> Result<()> {
    let pending: Vec<_> = files
        .iter()
        .filter(|(p, c)| fs::read(p).ok().as_deref() != Some(c.as_bytes()))
        .collect();
    let mut staged: Vec<(std::path::PathBuf, &Path)> = Vec::with_capacity(pending.len());
    let cleanup = |staged: &[(std::path::PathBuf, &Path)]| {
        for (tmp, _) in staged {
            let _ = fs::remove_file(tmp);
        }
    };
    for (n, (target, content)) in pending.iter().enumerate() {
        let written = (|| -> Result<std::path::PathBuf> {
            let parent = target
                .parent()
                .with_context(|| format!("Нет родительского каталога у {:?}", target))?;
            fs::create_dir_all(parent)
                .with_context(|| format!("Не удалось создать {:?}", parent))?;
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let tmp = parent.join(format!(".{name}.{}.{n}.tmp", std::process::id()));
            fs::write(&tmp, content).with_context(|| format!("Не удалось записать {:?}", tmp))?;
            Ok(tmp)
        })();
        match written {
            Ok(tmp) => staged.push((tmp, target.as_path())),
            Err(e) => {
                cleanup(&staged);
                return Err(e);
            }
        }
    }
    for (i, (tmp, target)) in staged.iter().enumerate() {
        if let Err(e) = fs::rename(tmp, target) {
            cleanup(&staged[i..]);
            return Err(e).with_context(|| format!("Не удалось заменить {:?}", target));
        }
    }
    Ok(())
}

/// Whether `disk` is the same card as `fresh`: body (line endings aside), directory and
/// freshness match. The provenance (`blob_sha`, `commit_sha`, `generated_by`) is not
/// content: it is rewritten only together with the card.
fn same_card(disk: &str, fresh: &str) -> bool {
    match (OkfCard::parse(disk), OkfCard::parse(fresh)) {
        (Ok(a), Ok(b)) => {
            normalize_line_endings(&a.body) == normalize_line_endings(&b.body)
                && a.frontmatter.directory == b.frontmatter.directory
                && a.frontmatter.freshness == b.frontmatter.freshness
        }
        _ => false,
    }
}

/// Whether `text` differs from the file at `path` (a missing file differs); line endings
/// do not count, so a CRLF checkout of the knowledge base is as good as the LF original.
fn file_differs(path: &Path, text: &str) -> bool {
    match fs::read(path) {
        Ok(bytes) => {
            bytes != text.as_bytes()
                && normalize_line_endings(&String::from_utf8_lossy(&bytes))
                    != normalize_line_endings(text)
        }
        Err(_) => true,
    }
}

/// Gives the index a stable order: subsystems by id; files, entrypoints, key files and
/// tags of each subsystem lexicographically. `key_symbols` keep the detector's order.
fn normalize_index(index: &mut L0Index) {
    index.subsystems.sort_by(|a, b| a.id.cmp(&b.id));
    // Deduplicate any subsystems that share the same id.
    // Give priority to non-Heuristic summary_source, then to larger files.len().
    let mut deduped: Vec<SubsystemInfo> = Vec::with_capacity(index.subsystems.len());
    for sub in index.subsystems.drain(..) {
        if let Some(last) = deduped.last_mut() {
            if last.id == sub.id {
                let prefer_sub = (sub.summary_source != SummarySource::Heuristic
                    && last.summary_source == SummarySource::Heuristic)
                    || (sub.summary_source == last.summary_source
                        && sub.files.len() > last.files.len());
                if prefer_sub {
                    *last = sub;
                }
                continue;
            }
        }
        deduped.push(sub);
    }
    index.subsystems = deduped;

    for s in &mut index.subsystems {
        s.files.sort_by(|a, b| a.path.cmp(&b.path));
        s.entrypoints.sort();
        s.key_files.sort();
        s.tags.sort();
    }
}

fn render_l0_json(index: &L0Index) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(index)?))
}

/// Writes a fresh L0–L2 knowledge base into `knowledge_dir`. Only `AGENTS.md` goes into
/// the repository (`analysis.root_dir`). Files whose bytes are unchanged are not rewritten.
pub fn generate(
    analysis: &ProjectAnalysis,
    subsystems: &[SubsystemInfo],
    knowledge_dir: &Path,
    opts: &GenerateOptions,
) -> Result<()> {
    let GenerateOptions {
        force,
        dry_run,
        agents_md,
    } = *opts;
    let base_dir = knowledge_dir.to_path_buf();
    let subsystems_dir = base_dir.join("subsystems");

    if base_dir.exists() && !force {
        anyhow::bail!(
            "Директория {:?} уже существует. Используйте флаг --force для перезаписи или команду update.",
            base_dir
        );
    }
    if dry_run {
        return Ok(());
    }

    let today = chrono_like_date();

    let mut l0_index = L0Index {
        schema: "https://json-schema.org/draft/2020-12/schema".to_string(),
        schema_version: CURRENT_L0_SCHEMA_VERSION,
        project_id: None,
        project: analysis.name.clone(),
        description: analysis.description.clone(),
        updated_at: today.clone(),
        project_type: analysis.project_type.display_name().to_string(),
        entrypoints: analysis.root_entrypoints.clone(),
        commands: analysis.commands.clone(),
        subsystems: subsystems.to_vec(),
        core_rules: analysis.rules.clone(),
        generator: Some(GeneratorStamp::current()),
    };
    normalize_index(&mut l0_index);

    // A forced rebuild drops cards of subsystems that no longer exist.
    if force && subsystems_dir.exists() {
        let keep: Vec<_> = l0_index
            .subsystems
            .iter()
            .map(|s| base_dir.join(&s.l1_path))
            .collect();
        if let Ok(entries) = fs::read_dir(&subsystems_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.extension().and_then(|e| e.to_str()) == Some("md")
                    && !keep.contains(&p)
                {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }

    write_if_changed(&base_dir.join("L0_index.json"), &render_l0_json(&l0_index)?)?;
    write_if_changed(
        &base_dir.join("L0_index.md"),
        &render_l0_markdown(&l0_index, &today),
    )?;
    let git = GitCtx::new(&analysis.root_dir);
    for sub in &l0_index.subsystems {
        write_if_changed(
            &base_dir.join(&sub.l1_path),
            &render_card_for(sub, analysis, "init", &git),
        )?;
    }
    let commands_path = base_dir.join(COMMANDS_REL_PATH);
    if analysis.commands.is_empty() {
        if force {
            remove_commands_file(&commands_path);
        }
    } else {
        write_if_changed(&commands_path, &render_commands_markdown(analysis))?;
    }

    if let Some(mode) = agents_md {
        update_or_create_root_agents_md(&analysis.root_dir, &analysis.name, mode)?;
    }

    Ok(())
}

/// Whether the entry `existing` stands for the detected module `detected` under another
/// layout (`api` for `src_api`, `core` for `main`). An entry still detected under its own
/// id is never taken by an alias.
fn is_layout_alias(
    existing: &str,
    detected: &str,
    detected_ids: &std::collections::HashSet<&str>,
) -> bool {
    !detected_ids.contains(existing)
        && (detected.strip_prefix("src_") == Some(existing)
            || existing == detected.trim_start_matches("src_")
            || (existing == "core" && matches!(detected, "src_core" | "main" | "src_main")))
}

/// Compares the knowledge base in `knowledge_dir` against the analyzed source tree.
pub fn audit(analysis: &ProjectAnalysis, knowledge_dir: &Path) -> Result<DriftReport> {
    audit_with_cache(analysis, knowledge_dir, &mut CardCache::new())
}

/// [`audit`] reading L1 cards through `cards`, so a caller checking Git staleness next
/// (`run_check`) does not read them again.
pub fn audit_with_cache(
    analysis: &ProjectAnalysis,
    knowledge_dir: &Path,
    cards: &mut CardCache,
) -> Result<DriftReport> {
    let base_dir = knowledge_dir.to_path_buf();
    let l0_path = base_dir.join("L0_index.json");
    if !l0_path.exists() {
        anyhow::bail!(
            "Knowledge base not found at {:?}. Run `context-init init` first.",
            l0_path
        );
    }
    let index = L0Index::load_from_file(&l0_path)?;

    let existing_sub_ids: Vec<String> = index.subsystems.iter().map(|s| s.id.clone()).collect();
    let fs_module_ids: Vec<String> = analysis
        .detected_modules
        .iter()
        .map(|m| m.id.clone())
        .collect();

    let detected_ids: std::collections::HashSet<&str> =
        fs_module_ids.iter().map(String::as_str).collect();

    let mut missing_in_fs = Vec::new();
    let mut up_to_date_count = 0;
    let mut format_issues = Vec::new();

    for sub in &index.subsystems {
        if let Some(text) = cached_card(cards, &base_dir.join(&sub.l1_path)) {
            if OkfCard::parse(text).is_err() {
                format_issues.push(format!("{}: missing OKF frontmatter", sub.id));
            }
        }
        let exists = if sub.parent.is_some() {
            // A split-off module lives only while its crate is still split.
            detected_ids.contains(sub.id.as_str())
                || fs_module_ids
                    .iter()
                    .any(|id| is_layout_alias(&sub.id, id, &detected_ids))
        } else if !sub.files.is_empty() {
            sub.files
                .iter()
                .any(|f| analysis.root_dir.join(&f.path).exists())
        } else if !sub.key_files.is_empty() {
            sub.key_files
                .iter()
                .any(|kf| analysis.root_dir.join(kf).exists())
        } else {
            let sub_fs_dir = analysis.root_dir.join(&sub.id);
            let sub_src_file_rs = analysis.root_dir.join("src").join(format!("{}.rs", sub.id));
            let sub_src_file_ts = analysis.root_dir.join("src").join(format!("{}.ts", sub.id));
            let sub_src_file_py = analysis.root_dir.join("src").join(format!("{}.py", sub.id));
            let sub_src_file_go = analysis.root_dir.join("src").join(format!("{}.go", sub.id));
            let sub_l1_file = base_dir.join(&sub.l1_path);
            sub_fs_dir.exists()
                || sub_src_file_rs.exists()
                || sub_src_file_ts.exists()
                || sub_src_file_py.exists()
                || sub_src_file_go.exists()
                || ((sub.id == "core" || sub.id == "src_core")
                    && (analysis.root_dir.join("src/main.rs").exists()
                        || analysis.root_dir.join("src/lib.rs").exists()))
                || fs_module_ids.contains(&sub.id)
                || fs_module_ids.contains(&format!("src_{}", sub.id))
                || sub_l1_file.exists()
        };

        if !exists {
            missing_in_fs.push(sub.id.clone());
        } else {
            up_to_date_count += 1;
        }
    }

    let mut untracked_in_knowledge = Vec::new();
    for fs_id in &fs_module_ids {
        let is_tracked = existing_sub_ids
            .iter()
            .any(|ex| ex == fs_id || is_layout_alias(ex, fs_id, &detected_ids));
        if !is_tracked {
            untracked_in_knowledge.push(fs_id.clone());
        }
    }

    if let Some(stamp) = &index.generator {
        if version_newer(&stamp.version, crate::VERSION) {
            format_issues.push(format!(
                "generator {} is newer than running {}",
                stamp.version,
                crate::VERSION
            ));
        }
    }

    Ok(DriftReport {
        missing_in_fs,
        untracked_in_knowledge,
        up_to_date_count,
        format_issues,
    })
}

/// Error text when the knowledge base was written by a generator newer than the running binary.
pub fn newer_generator_message(index: &L0Index) -> Option<String> {
    let stamp = index.generator.as_ref()?;
    version_newer(&stamp.version, crate::VERSION).then(|| {
        format!(
            "knowledge base was generated by context-init {} which is newer than running {}; upgrade the binary",
            stamp.version,
            crate::VERSION
        )
    })
}

/// Numeric components of a `major.minor.patch[-pre][+build]` version; unparsable ones are 0.
/// Pre-release and build suffixes are ignored (`0.3.0-rc1` compares equal to `0.3.0`).
fn version_components(v: &str) -> Vec<u64> {
    v.split(['-', '+'])
        .next()
        .unwrap_or("")
        .split('.')
        .map(|c| c.trim().parse::<u64>().unwrap_or(0))
        .collect()
}

/// Whether `candidate` is a strictly newer version than `running` (per-component compare).
pub(crate) fn version_newer(candidate: &str, running: &str) -> bool {
    let (mut a, mut b) = (version_components(candidate), version_components(running));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// Incrementally merges `new_subsystems` into the knowledge base in `knowledge_dir`
/// (creating it if missing). Returns `(added, updated)`.
///
/// Quiet by design: everything is rendered in memory first, and when no file would
/// change nothing is written (`updated_at` included). Only a real difference bumps
/// `updated_at` and rewrites the files whose bytes changed. Cards that are not
/// generator output (hand- or agent-edited) are left alone.
///
/// Summaries follow their provenance: only a `Heuristic` summary is refreshed from the
/// detector (one that lost its generated prefix is reclassified `Manual` and kept); any
/// other summary is kept and flagged `needs_review` when the subsystem's file set changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UpdateStats {
    pub added: usize,
    /// Existing subsystems whose card or index entry actually changed.
    pub updated: usize,
    pub pruned: usize,
}

/// Update counts and the subsystem IDs actually removed, for CLI/MCP reporting.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateReport {
    pub stats: UpdateStats,
    pub pruned_ids: Vec<String>,
}

pub fn update(
    analysis: &ProjectAnalysis,
    new_subsystems: &[SubsystemInfo],
    knowledge_dir: &Path,
    agents_md: Option<StorageMode>,
) -> Result<(usize, usize)> {
    let stats = update_with_options(analysis, new_subsystems, knowledge_dir, agents_md, false)?;
    Ok((stats.added, stats.updated))
}

pub fn update_with_options(
    analysis: &ProjectAnalysis,
    new_subsystems: &[SubsystemInfo],
    knowledge_dir: &Path,
    agents_md: Option<StorageMode>,
    prune: bool,
) -> Result<UpdateStats> {
    Ok(update_with_report(analysis, new_subsystems, knowledge_dir, agents_md, prune)?.stats)
}

/// Updates the knowledge base and reports the IDs removed as no longer detected: the plan of
/// [`plan_update`], applied.
pub fn update_with_report(
    analysis: &ProjectAnalysis,
    new_subsystems: &[SubsystemInfo],
    knowledge_dir: &Path,
    agents_md: Option<StorageMode>,
    prune: bool,
) -> Result<UpdateReport> {
    let l0_path = knowledge_dir.join("L0_index.json");
    if !l0_path.exists() {
        // Если базы не было, создаем с нуля
        let opts = GenerateOptions {
            agents_md,
            ..GenerateOptions::default()
        };
        generate(analysis, new_subsystems, knowledge_dir, &opts)?;
        return Ok(UpdateReport {
            stats: UpdateStats {
                added: new_subsystems.len(),
                updated: 0,
                pruned: 0,
            },
            pruned_ids: Vec::new(),
        });
    }
    let opts = PlanOptions { prune, agents_md };
    let plan = plan_update(analysis, new_subsystems, knowledge_dir, &opts)?;
    apply_plan(&plan)?;
    Ok(plan.report)
}

/// Knobs of [`plan_update`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PlanOptions {
    /// Drop subsystems that are no longer detected (`update --prune`). `check` plans with
    /// this on: what `update --prune` would change is exactly what `check` calls drift.
    pub prune: bool,
    /// Also plan the navigation section of the repository's `AGENTS.md`.
    pub agents_md: Option<StorageMode>,
}

/// What `update` would do, computed without touching the disk: the one answer shared by
/// `update` (which applies it) and `check` (which reports it as drift when it is not empty).
#[derive(Debug, Clone)]
pub struct UpdatePlan {
    /// The index as it would be written.
    pub index: L0Index,
    /// Files whose content would change, line endings aside; the index is last.
    pub files: Vec<(std::path::PathBuf, String)>,
    /// Files that would be removed.
    pub removals: Vec<std::path::PathBuf>,
    pub report: UpdateReport,
    /// Existing subsystems whose index entry or generator-owned card would change.
    pub changed_ids: Vec<String>,
    /// Detected subsystems the index does not have yet.
    pub new_ids: Vec<String>,
    /// Names of the planned files that belong to no subsystem (`cli/commands.md`,
    /// `L0_index.md`, `AGENTS.md`, ...).
    pub project_files: Vec<String>,
    /// `AGENTS.md` holds a merge conflict that replacing the section would not settle: it
    /// is left to a person.
    pub agents_md_conflict: bool,
}

impl UpdatePlan {
    /// Whether `update` would write nothing.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.removals.is_empty()
    }
}

/// Writes what `plan` says: removals first (a retried run replans them away), then every
/// file through [`commit_files`], the index last.
pub fn apply_plan(plan: &UpdatePlan) -> Result<()> {
    for path in &plan.removals {
        if path.ends_with(COMMANDS_REL_PATH) {
            remove_commands_file(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
    commit_files(&plan.files)
}

/// Computes the update of the knowledge base in `knowledge_dir` from a fresh detection,
/// merging `new_subsystems` into the recorded index. Pure: reads the disk, writes nothing.
///
/// Quiet by design: a file is planned only when its content differs from the disk, so a
/// source change that renders no differently plans nothing, `updated_at` included. Cards
/// that are not generator output (hand- or agent-edited) are left alone and never counted
/// as drift. Summaries follow their provenance: only a `Heuristic` summary is refreshed from
/// the detector (one that lost its generated prefix is reclassified `Manual` and kept); any
/// other summary is kept and flagged `needs_review` when the subsystem's file set changed.
///
/// Fails when the index was written by a newer generator.
pub fn plan_update(
    analysis: &ProjectAnalysis,
    new_subsystems: &[SubsystemInfo],
    knowledge_dir: &Path,
    opts: &PlanOptions,
) -> Result<UpdatePlan> {
    let base_dir = knowledge_dir.to_path_buf();
    let l0_path = base_dir.join("L0_index.json");
    let mut index = L0Index::load_from_file(&l0_path)?;
    if let Some(msg) = newer_generator_message(&index) {
        anyhow::bail!(msg);
    }
    index.project = analysis.name.clone();
    let git = GitCtx::new(&analysis.root_dir);
    let mut cards = CardCache::new();
    let old_entries = persisted_entries(&index)?;
    let old_subsystems: BTreeMap<String, SubsystemInfo> = index
        .subsystems
        .iter()
        .map(|s| (s.id.clone(), s.clone()))
        .collect();
    // What the previous run would have rendered: a card still equal to it is untouched
    // generator output and may be refreshed; anything else was edited by hand or by an agent.
    let old_analysis = ProjectAnalysis {
        commands: index.commands.clone(),
        ..analysis.clone()
    };
    index.commands = analysis.commands.clone();
    index.entrypoints = analysis.root_entrypoints.clone();
    index.core_rules = analysis.rules.clone();

    let mut new_ids: Vec<String> = Vec::new();
    let mut matched_existing_ids = std::collections::HashSet::new();
    let detected_ids: std::collections::HashSet<&str> =
        new_subsystems.iter().map(|s| s.id.as_str()).collect();
    for new_sub in new_subsystems {
        // An exact id wins over the layout aliases.
        let alias = |s: &SubsystemInfo| {
            !matched_existing_ids.contains(&s.id)
                && is_layout_alias(&s.id, &new_sub.id, &detected_ids)
        };
        let pos = index
            .subsystems
            .iter()
            .position(|s| s.id == new_sub.id)
            .or_else(|| index.subsystems.iter().position(alias));
        if let Some(pos) = pos {
            let existing = &mut index.subsystems[pos];
            matched_existing_ids.insert(existing.id.clone());
            merge_detected(existing, new_sub);
        } else {
            new_ids.push(new_sub.id.clone());
            matched_existing_ids.insert(new_sub.id.clone());
            index.subsystems.push(new_sub.clone());
        }
    }

    // Split-off modules whose crate is no longer split are gone, cards included. A checkout
    // follows its own sources only: what a sibling worktree has never decides the result.
    let mut superseded = Vec::new();
    let mut pruned_ids = Vec::new();
    index.subsystems.retain(|s| {
        let keep = if opts.prune {
            matched_existing_ids.contains(&s.id)
        } else {
            s.parent.is_none() || matched_existing_ids.contains(&s.id)
        };
        if !keep {
            superseded.push(s.l1_path.clone());
            pruned_ids.push(s.id.clone());
        }
        keep
    });
    let removals_cards: Vec<_> = superseded
        .iter()
        .filter_map(|l1| safe_join(&base_dir, l1))
        .filter(|card| card.exists())
        .collect();
    normalize_index(&mut index);

    // Existing subsystems whose index entry changed; those with a changed card join below.
    let mut changed: std::collections::BTreeSet<String> = persisted_entries(&index)?
        .into_iter()
        .filter(|(id, entry)| old_entries.get(id).is_some_and(|old| old != entry))
        .map(|(id, _)| id)
        .collect();

    // Render everything in memory; generator-owned cards only.
    let mut files: Vec<(std::path::PathBuf, String)> = Vec::new();
    let mut project_files: Vec<String> = Vec::new();
    for sub in &index.subsystems {
        let Some(card) = safe_join(&base_dir, &sub.l1_path) else {
            continue;
        };
        // Subsystems the detector no longer finds keep their entry and card as they are.
        if !matched_existing_ids.contains(&sub.id) {
            continue;
        }
        let is_new = new_ids.contains(&sub.id);
        let ownership = if is_new {
            Ownership::Generated
        } else {
            let mut candidates: Vec<(&SubsystemInfo, &ProjectAnalysis)> = vec![(sub, analysis)];
            if let Some(old) = old_subsystems.get(&sub.id) {
                candidates.push((old, &old_analysis));
            }
            classify_card(cached_card(&mut cards, &card), &candidates)
        };
        let shown = match &ownership {
            Ownership::Edited => continue,
            Ownership::Generated => sub.clone(),
            Ownership::GeneratedWithHeader(header) => header.apply(sub),
        };
        let role = "update";
        let model = shown.summary_model.as_deref().unwrap_or("none");
        let comparable = render_subsystem_card_okf(&shown, analysis, None, role, model);
        let content = match cached_card(&mut cards, &card) {
            Some(disk) if same_card(disk, &comparable) => disk.to_string(),
            _ => render_card_for(&shown, analysis, role, &git),
        };
        if file_differs(&card, &content) {
            if !is_new {
                changed.insert(sub.id.clone());
            }
            files.push((card, content));
        }
    }
    let commands_path = base_dir.join(COMMANDS_REL_PATH);
    let mut removals = removals_cards;
    if analysis.commands.is_empty() {
        if commands_path.exists() {
            removals.push(commands_path.clone());
            project_files.push(COMMANDS_REL_PATH.to_string());
        }
    } else {
        let text = render_commands_markdown(analysis);
        if file_differs(&commands_path, &text) {
            files.push((commands_path, text));
            project_files.push(COMMANDS_REL_PATH.to_string());
        }
    }
    let mut agents_md_conflict = false;
    if let Some(mode) = opts.agents_md {
        let path = analysis.root_dir.join("AGENTS.md");
        match render_root_agents_md(&analysis.root_dir, &analysis.name, mode) {
            Some(text) if file_differs(&path, &text) => {
                files.push((path, text));
                project_files.push("AGENTS.md".to_string());
            }
            Some(_) => {}
            None => agents_md_conflict = true,
        }
    }

    // The index and its markdown twin. `updated_at` and the generator stamp move only with
    // a change of the index itself: repairing a card or `commands.md` leaves them alone.
    let l0_md_path = base_dir.join("L0_index.md");
    let index_differs = file_differs(&l0_path, &render_l0_json(&index)?)
        || file_differs(&l0_md_path, &render_l0_markdown(&index, &index.updated_at));
    if index_differs {
        index.updated_at = chrono_like_date();
        index.generator = Some(GeneratorStamp::current());
        if file_differs(&l0_md_path, &render_l0_markdown(&index, &index.updated_at)) {
            files.push((l0_md_path, render_l0_markdown(&index, &index.updated_at)));
            project_files.push("L0_index.md".to_string());
        }
        files.push((l0_path, render_l0_json(&index)?));
        project_files.push("L0_index.json".to_string());
    }

    let pruned = pruned_ids.len();
    Ok(UpdatePlan {
        report: UpdateReport {
            stats: UpdateStats {
                added: new_ids.len(),
                updated: changed.len(),
                pruned,
            },
            pruned_ids,
        },
        changed_ids: changed.into_iter().collect(),
        new_ids,
        project_files,
        agents_md_conflict,
        files,
        removals,
        index,
    })
}

/// Name `analysis` should carry in a project whose index recorded `recorded`: a name declared
/// by a manifest always wins; a name derived from the directory is replaced by the recorded
/// one, so a clone in a directory with another name renders the same files. Call before the
/// subsystems are built: heuristic summaries embed the name.
pub fn settle_name(analysis: &mut ProjectAnalysis, recorded: &str) {
    if analysis.name_source == NameSource::Declared
        || recorded.is_empty()
        || analysis.name == recorded
    {
        return;
    }
    let derived = format!("Проект {}", analysis.name);
    if analysis.description == derived {
        analysis.description = format!("Проект {recorded}");
    }
    analysis.name = recorded.to_string();
}

/// Whether the index was written with `rtk`-prefixed commands: `Some(true)` if any recorded
/// command, test command or rule carries the prefix, `Some(false)` if commands are recorded
/// without it, `None` when the index records no command at all.
pub fn recorded_rtk(index: &L0Index) -> Option<bool> {
    let c = &index.commands;
    let commands: Vec<&str> = [&c.build, &c.test, &c.lint, &c.fmt, &c.run]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .chain(c.custom.values().map(String::as_str))
        .chain(
            index
                .subsystems
                .iter()
                .filter_map(|s| s.test_command.as_deref()),
        )
        .collect();
    if commands.is_empty() {
        return None;
    }
    Some(commands.iter().any(|cmd| cmd.starts_with("rtk ")))
}

/// Whether the index looks like it was built with `--deep`: a plain detection records at
/// most 10 symbols per subsystem, a deep one up to 30.
pub fn recorded_deep(index: &L0Index) -> bool {
    index.subsystems.iter().any(|s| s.key_symbols.len() > 10)
}

/// Index entries by id as they are persisted: in-memory-only fields do not count.
fn persisted_entries(index: &L0Index) -> Result<BTreeMap<String, serde_json::Value>> {
    index
        .subsystems
        .iter()
        .map(|s| Ok((s.id.clone(), serde_json::to_value(s)?)))
        .collect()
}

/// Merges a freshly detected subsystem into its index entry: a generated heuristic summary
/// follows the detector (a hand-edited one turns `Manual`), a non-heuristic summary is
/// flagged `needs_review` when the file set changed, technical fields always follow the
/// detector.
fn merge_detected(existing: &mut SubsystemInfo, new_sub: &SubsystemInfo) {
    if existing.summary_source == SummarySource::Heuristic {
        let generated = GENERATED_SUMMARY_PREFIXES
            .iter()
            .any(|p| existing.summary.starts_with(p));
        if generated {
            existing.summary = new_sub.summary.clone();
        } else {
            // Edited by hand without touching provenance: never overwrite it.
            existing.summary_source = SummarySource::Manual;
        }
    }
    if existing.summary_source != SummarySource::Heuristic
        && file_paths(existing) != file_paths(new_sub)
    {
        existing.needs_review = true;
    }
    existing.files = new_sub.files.clone();
    existing.entrypoints = new_sub.entrypoints.clone();
    existing.key_files = new_sub.key_files.clone();
    existing.key_symbols = new_sub.key_symbols.clone();
    existing.symbols_digest = new_sub.symbols_digest.clone();
    existing.test_command = new_sub.test_command.clone();
    existing.tokens = new_sub.tokens;
    existing.parent = new_sub.parent.clone();
}

/// New summary for one subsystem, merged by [`apply_summaries`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryUpdate {
    pub id: String,
    pub name: Option<String>,
    pub summary: String,
    pub tags: Option<Vec<String>>,
}

/// Merges `updates` into the knowledge base in `knowledge_dir` with provenance
/// `source`/`model` (clearing `needs_review`) and re-renders what depends on them: the
/// cards that were untouched generator output, `L0_index.md`, `L0_index.json` and, with
/// `agents_md`, the navigation section of `AGENTS.md`. Returns the number of subsystems
/// updated.
///
/// Whether a card is untouched is judged against the render of the index *before* the
/// merge: judged after it, every card would look hand-edited and freeze forever. A card
/// that was edited (by hand or otherwise) keeps its old text, while `L0_index.md` and
/// `L0_index.json` still get the new summary (`AGENTS.md` carries no summaries). A
/// re-rendered card keeps the `source` recorded on disk (only the summary changes, not the
/// binding to the sources), so Git drift stays visible to `check` until `update` runs.
///
/// Rejects the whole call, writing nothing, when any id is not in the index. Files are
/// written through [`commit_files`] (temporary files, then `rename`; index last).
pub fn apply_summaries(
    analysis: &ProjectAnalysis,
    knowledge_dir: &Path,
    updates: &[SummaryUpdate],
    source: SummarySource,
    model: Option<&str>,
    agents_md: Option<StorageMode>,
) -> Result<usize> {
    let l0_path = knowledge_dir.join("L0_index.json");
    let mut index = L0Index::load_from_file(&l0_path)?;
    let unknown: Vec<&str> = updates
        .iter()
        .filter(|u| !index.subsystems.iter().any(|s| s.id == u.id))
        .map(|u| u.id.as_str())
        .collect();
    if !unknown.is_empty() {
        anyhow::bail!(
            "Подсистемы отсутствуют в индексе: {}; сводки не применены",
            unknown.join(", ")
        );
    }
    // Cards were rendered with the commands recorded in the index, not today's analysis.
    let card_analysis = ProjectAnalysis {
        commands: index.commands.clone(),
        ..analysis.clone()
    };

    let before = index.clone();
    let mut applied: Vec<String> = Vec::new();
    let mut pristine: Vec<String> = Vec::new();
    let mut cards = CardCache::new();
    for upd in updates {
        let sub = index
            .subsystems
            .iter_mut()
            .find(|s| s.id == upd.id)
            .expect("ids validated above");
        // Judged once, before the first merge into this subsystem.
        if !applied.contains(&sub.id) {
            applied.push(sub.id.clone());
            if safe_join(knowledge_dir, &sub.l1_path)
                .is_some_and(|card| card_is_pristine(&card, sub, &card_analysis, &mut cards))
            {
                pristine.push(sub.id.clone());
            }
        }
        if let Some(name) = &upd.name {
            sub.name = name.clone();
        }
        sub.summary = upd.summary.clone();
        if let Some(tags) = &upd.tags {
            sub.tags = tags.clone();
        }
        sub.summary_source = source;
        sub.summary_model = model.map(str::to_string);
        sub.needs_review = false;
    }
    normalize_index(&mut index);
    if index != before {
        index.updated_at = chrono_like_date();
    }
    index.generator = Some(GeneratorStamp::current());

    let mut files: Vec<(std::path::PathBuf, String)> = Vec::new();
    let git = GitCtx::new(&analysis.root_dir);
    for sub in &index.subsystems {
        if !pristine.contains(&sub.id) {
            continue;
        }
        if let Some(card) = safe_join(knowledge_dir, &sub.l1_path) {
            // A fresh render so `generated_by` follows the new provenance even when the text
            // is unchanged, but bound to the sources the card on disk recorded: the body comes
            // from index fields that may lag HEAD, and restamping would hide that drift.
            let mut content = render_card_for(sub, &card_analysis, "update", &git);
            let disk_source = cached_card(&mut cards, &card)
                .and_then(|d| OkfCard::parse(d).ok())
                .map(|c| c.frontmatter.source);
            if let (Some(source), Ok(mut fresh)) = (disk_source, OkfCard::parse(&content)) {
                fresh.frontmatter.source = source;
                content = fresh.to_markdown();
            }
            files.push((card, content));
        }
    }
    files.push((
        knowledge_dir.join("L0_index.md"),
        render_l0_markdown(&index, &index.updated_at),
    ));
    if let Some(mode) = agents_md {
        if let Some(text) = render_root_agents_md(&analysis.root_dir, &analysis.name, mode) {
            files.push((analysis.root_dir.join("AGENTS.md"), text));
        }
    }
    // The index commits the change: written last, so a failed rename before it leaves the
    // old index, against which a retry re-applies the same updates.
    files.push((l0_path, render_l0_json(&index)?));
    commit_files(&files)?;
    Ok(applied.len())
}

fn render_l0_markdown(index: &L0Index, date: &str) -> String {
    let mut md = format!(
        "# 🗺 Карта архитектуры: {} (L0)\n\n> **Стек:** {} | **Обновлено:** {}\n> **Описание:** {}\n\n",
        index.project, index.project_type, date, index.description
    );

    if !index.entrypoints.is_empty() {
        md.push_str("## 🚪 Точки входа (Root Entrypoints)\n");
        for ep in &index.entrypoints {
            md.push_str(&format!("- `{}`\n", ep));
        }
        md.push('\n');
    }

    md.push_str("## ⚡️ Быстрые команды\n```bash\n");
    if let Some(cmd) = &index.commands.build {
        md.push_str(&format!("# Сборка\n{}\n\n", cmd));
    }
    if let Some(cmd) = &index.commands.test {
        md.push_str(&format!("# Тесты\n{}\n\n", cmd));
    }
    if let Some(cmd) = &index.commands.lint {
        md.push_str(&format!("# Линтер\n{}\n\n", cmd));
    }
    if let Some(cmd) = &index.commands.run {
        md.push_str(&format!("# Запуск\n{}\n\n", cmd));
    }
    md.push_str("```\n\n");

    md.push_str("## 🧩 Каталог подсистем (L1)\n\n");
    md.push_str("| Подсистема | Роль / Назначение | Точки входа | L1 Карточка |\n");
    md.push_str("| :--- | :--- | :--- | :--- |\n");

    for s in &index.subsystems {
        let ep_str = if s.entrypoints.is_empty() {
            "-".to_string()
        } else {
            s.entrypoints.join(", ")
        };
        md.push_str(&format!(
            "| **{}** | {} | `{}` | [{}]({}) |\n",
            s.name, s.summary, ep_str, s.l1_path, s.l1_path
        ));
    }

    md.push_str("\n## 📋 Инварианты и правила проекта\n");
    for rule in &index.core_rules {
        md.push_str(&format!("- {}\n", rule));
    }

    md
}

/// Files the card details: those in `key_files`, all of `files` when `key_files` is empty.
fn shown_files(sub: &SubsystemInfo) -> Vec<&SubsystemFile> {
    let keys: BTreeSet<&str> = sub.key_files.iter().map(String::as_str).collect();
    sub.files
        .iter()
        .filter(|f| keys.is_empty() || keys.contains(f.path.as_str()))
        .collect()
}

/// Start of the card line about the files it does not show.
pub const KEY_FILES_HINT: &str = "Показаны ключевые файлы: ";

/// The CLI command a card names for the files it does not show.
pub fn toc_cli_command(subsystem_id: &str) -> String {
    format!("`context-init pack {subsystem_id} --toc`")
}

fn render_subsystem_card(sub: &SubsystemInfo, analysis: &ProjectAnalysis) -> String {
    let mut md = format!(
        "# Подсистема: {} (L1)\n\n{}\n\n> **Идентификатор:** `{}`\n> **Теги:** {}\n\n",
        sub.name,
        sub.summary,
        sub.id,
        sub.tags.join(", ")
    );

    // Точки входа и ключевые файлы
    md.push_str("## 📁 Точки входа и структура файлов\n\n");
    if !sub.files.is_empty() {
        md.push_str("| Файл | Статус |\n| :--- | :--- |\n");
        let shown = shown_files(sub);
        for file in &shown {
            let badge = if file.is_entrypoint {
                "⭐ Точка входа"
            } else {
                "Исходный код"
            };
            md.push_str(&format!("| `{}` | {} |\n", file.path, badge));
        }
        md.push('\n');
        if shown.len() < sub.files.len() {
            md.push_str(&format!(
                "{KEY_FILES_HINT}{} из {}. Полный список: {}.\n\n",
                shown.len(),
                sub.files.len(),
                toc_cli_command(&sub.id)
            ));
        }
    } else if !sub.key_files.is_empty() {
        md.push_str("| Файл | Статус |\n| :--- | :--- |\n");
        for file in &sub.key_files {
            let is_ep = sub.entrypoints.iter().any(|ep| ep == file);
            let badge = if is_ep {
                "⭐ Точка входа"
            } else {
                "Исходный код"
            };
            md.push_str(&format!("| `{}` | {} |\n", file, badge));
        }
        md.push('\n');
    } else {
        md.push_str(&format!("- Директория: `{}`\n\n", sub.id));
    }

    // Сигнатуры и символы
    if !sub.key_symbols.is_empty() {
        md.push_str("## 🔑 Ключевой контракт и экспорты\n```text\n");
        for sym in &sub.key_symbols {
            md.push_str(&format!("{}\n", sym));
        }
        md.push_str("```\n\n");
    }

    // Проверка и тестирование
    md.push_str("## 🧪 Запуск и тестирование\n```bash\n");
    if let Some(cmd) = &sub.test_command {
        md.push_str(&format!("{}\n", cmd));
    } else if let Some(cmd) = &analysis.commands.test {
        md.push_str(&format!("{}\n", cmd));
    } else {
        md.push_str("# Проверьте общие тесты проекта\n");
    }
    md.push_str("```\n");

    md
}

const COMMANDS_REL_PATH: &str = "cli/commands.md";

fn remove_commands_file(commands_path: &Path) {
    let _ = fs::remove_file(commands_path);
    if let Some(dir) = commands_path.parent() {
        // Only removes `cli/` when no other files remain inside it.
        let _ = fs::remove_dir(dir);
    }
}

fn render_commands_markdown(analysis: &ProjectAnalysis) -> String {
    format!(
        "# 🛠 Справочник команд: {} (L2)\n\n> Автоматически извлечено из конфигурации проекта ({})\n{}",
        analysis.name,
        analysis.project_type.display_name(),
        render_command_tables(&analysis.commands)
    )
}

/// Body of `cli/commands.md` below its header; starts with a blank line.
fn render_command_tables(commands: &ProjectCommands) -> String {
    let mut md = String::new();

    if commands.has_standard() {
        md.push_str("\n## Стандартные команды жизненного цикла\n\n");
        md.push_str("| Задача | Команда |\n| :--- | :--- |\n");

        if let Some(cmd) = &commands.build {
            md.push_str(&format!("| **Сборка** | `{}` |\n", cmd));
        }
        if let Some(cmd) = &commands.test {
            md.push_str(&format!("| **Тестирование** | `{}` |\n", cmd));
        }
        if let Some(cmd) = &commands.lint {
            md.push_str(&format!("| **Линтинг** | `{}` |\n", cmd));
        }
        if let Some(cmd) = &commands.fmt {
            md.push_str(&format!("| **Форматирование** | `{}` |\n", cmd));
        }
        if let Some(cmd) = &commands.run {
            md.push_str(&format!("| **Запуск** | `{}` |\n", cmd));
        }
    }

    if !commands.custom.is_empty() {
        md.push_str("\n## Пользовательские скрипты и задачи\n\n");
        md.push_str("| Скрипт | Выполняемая команда |\n| :--- | :--- |\n");
        for (name, cmd) in &commands.custom {
            md.push_str(&format!("| `{}` | `{}` |\n", name, cmd));
        }
    }

    if commands.build.is_some() || commands.test.is_some() {
        md.push_str("\n## Быстрый запуск\n```bash\n");
        if let Some(cmd) = &commands.build {
            md.push_str(&format!("{}\n", cmd));
        }
        if let Some(cmd) = &commands.test {
            md.push_str(&format!("{}\n", cmd));
        }
        md.push_str("```\n");
    }

    md
}

fn update_or_create_root_agents_md(
    root: &Path,
    project_name: &str,
    mode: StorageMode,
) -> Result<()> {
    if let Some(content) = render_root_agents_md(root, project_name, mode) {
        write_if_changed(&root.join("AGENTS.md"), &content)?;
    }
    Ok(())
}

/// Byte offsets and text of the level 1–2 ATX headings of `markdown`, skipping fenced code
/// blocks. A fence that is never closed is read as plain text: otherwise a section appended
/// after it would not be found again and every run would append another one.
fn top_level_headings(markdown: &str) -> Vec<(usize, &str)> {
    // The marker and length of a fence line, plus whatever follows the marker run.
    fn fence(line: &str) -> Option<(char, usize, &str)> {
        let line = line.trim_start();
        let marker = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let rest = line.trim_start_matches(marker);
        let len = line.len() - rest.len();
        (len >= 3).then_some((marker, len, rest.trim()))
    }

    let mut offset = 0;
    let lines: Vec<(usize, &str)> = markdown
        .split_inclusive('\n')
        .map(|line| {
            let start = offset;
            offset += line.len();
            (start, line.trim_end())
        })
        .collect();

    let mut headings = Vec::new();
    let mut next = 0;
    while let Some(&(start, line)) = lines.get(next) {
        next += 1;
        // A backtick in the info string makes the line inline code, not a fence.
        let opening = fence(line).filter(|&(m, _, info)| m != '`' || !info.contains('`'));
        if let Some((marker, len, _)) = opening {
            let closing = lines[next..].iter().position(|(_, l)| {
                fence(l).is_some_and(|(m, n, rest)| m == marker && n >= len && rest.is_empty())
            });
            if let Some(closing) = closing {
                next += closing + 1;
            }
        } else if line.starts_with("# ") || line.starts_with("## ") {
            headings.push((start, line));
        }
    }
    headings
}

/// `AGENTS.md` at `root` with its navigation section replaced (or appended, or a new file).
/// Only that section, up to the next level 1–2 heading, belongs to the generator.
/// The section points at the subsystem map instead of listing it: `AGENTS.md` is loaded on
/// every turn, and the list grows with the repository.
///
/// `None` leaves the file alone: replacing the section would leave a part of a merge
/// conflict behind (see [`tears_conflict`]).
fn render_root_agents_md(root: &Path, project_name: &str, mode: StorageMode) -> Option<String> {
    let agents_path = root.join("AGENTS.md");
    let section_header = "## 🗺 Архитектурная карта и навигация (OpenViking L0-L2)";

    // A central base has no index file inside the repository to point at.
    let (storage_note, map_pointer) = match mode {
        StorageMode::Central => (
            "которая хранится вне репозитория. Для навигации используйте её вместо чтения исходников целиком.",
            "`context_get_subsystems` (MCP)",
        ),
        StorageMode::Repo => (
            "которая лежит в `.context-init/knowledge/` и коммитится вместе с кодом. Людям можно читать её напрямую; агентам — предпочитать MCP/`pack` ниже: это компактнее и учитывает бюджет токенов. После структурных изменений запустите `context-init update` и закоммитьте изменения базы в том же PR.",
            "`context_get_subsystems` (MCP) или `.context-init/knowledge/L0_index.md`",
        ),
    };
    let map_content = format!(
        "\n\n{}\n\nПроект `{}` описан трехуровневой базой знаний context-init (L0-L2), {}\n\n\
### ⚡ MCP-First Protocol (context-init)\n\n\
Во все вызовы передавайте `\"path\": \"<repo_root>\"`.\n\n\
1. `context_get_subsystems` — карта подсистем проекта (L0).\n\
2. `context_get_subsystem(subsystem_id)` — компактная L1-карточка подсистемы.\n\
3. `context_pack(subsystem_id, mode=\"toc\")` — символы со строками; `context_pack(subsystem_id, compress=true)` — AST-сжатый код (`style=\"compact\"` по умолчанию).\n\
4. `context_pack(subsystem_id, files=[\"<file>\"], compress=false)` — точный код нужных файлов.\n\
5. `context_check` — проверка архитектурного дрейфа перед сдачей задачи.\n\n\
Ответ с `truncated: true` — повторите вызов с `cursor` из футера или сузьте `files`.\n\n\
Без доступа к MCP (субагенты, скрипты): `rtk context-init pack <subsystem_id> --compress --max-lines 200` (`--toc`, `--files <f> --no-compress`, `--cursor \"cur_...\"`) и `rtk context-init check --compact`. Кто вызывает функцию Rust и что затронет её правка: `rtk context-init graph <имя>` (`--mode impact`), а не `rg`.\n\n\
### 📦 Подсистемы\n\n\
Перечень подсистем здесь не дублируется: {}.\n",
        section_header, project_name, storage_note, map_pointer
    );

    if agents_path.exists() {
        let existing = fs::read_to_string(&agents_path).unwrap_or_default();
        // Matched by prefix: older versions wrote other suffixes after the title.
        let mut headings = top_level_headings(&existing).into_iter();
        let start = headings
            .find(|(_, line)| line.starts_with("## 🗺 Архитектурная карта и навигация"))
            .map(|(offset, _)| offset);
        let before = existing[..start.unwrap_or(existing.len())].trim_end();
        let after = match (start, headings.next()) {
            (Some(_), Some((offset, _))) => &existing[offset..],
            _ => "",
        };

        let mut content = if before.is_empty() {
            map_content.trim_start().to_string()
        } else {
            format!("{}\n\n{}", before, map_content.trim_start())
        };
        if !after.is_empty() {
            content.push('\n');
            content.push_str(after);
        }
        (!tears_conflict(root, &existing, &content)).then_some(content)
    } else {
        let mut initial = format!(
            "# Инструкции для ИИ-агентов в проекте {}\n\nДанный проект настроен для автономной работы ассистентов.",
            project_name
        );
        initial.push_str(&map_content);
        Some(initial)
    }
}

/// Whether writing `rendered` over an `AGENTS.md` with conflict markers would leave a part
/// of a conflict. It would when markers remain and either the render removed something
/// other than whole hunks (as many opening, separating and closing lines), or Git says they
/// are a conflict rather than committed text. A conflict wholly inside the section is gone.
fn tears_conflict(root: &Path, existing: &str, rendered: &str) -> bool {
    fn markers(text: &str) -> [usize; 3] {
        let count = |is: fn(&str) -> bool| text.lines().filter(|l| is(l)).count();
        [
            count(|l| l.starts_with("<<<<<<< ")),
            count(|l| l == "======="),
            count(|l| l.starts_with(">>>>>>> ")),
        ]
    }
    if !has_conflict_markers(existing) {
        return false;
    }
    let left = markers(rendered);
    if left[0] == 0 && left[2] == 0 {
        return false;
    }
    // The new section has no marker lines, so a render only removes them.
    let [opening, separating, closing] =
        std::array::from_fn(|i| markers(existing)[i].saturating_sub(left[i]));
    opening != separating || separating != closing || project_file_in_conflict(root, "AGENTS.md")
}

/// Disambiguates an ID by appending a deterministic 8-hex SHA-256 suffix of `raw_key`.
///
/// Ensures the resulting ID is at most 64 characters long and does not have double separators.
pub fn disambiguate_id(base_id: &str, raw_key: &str) -> String {
    let digest = Sha256::digest(raw_key.as_bytes());
    let hex8: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    let prefix = base_id.chars().take(55).collect::<String>();
    let prefix = prefix.trim_end_matches(['_', '-']);
    let prefix = if prefix.is_empty() { "m" } else { prefix };
    format!("{prefix}_{hex8}")
}

/// Turns a module path into a subsystem id matching `SUBSYSTEM_ID_PATTERN`.
///
/// Separators and other characters become `_`; ids with no ASCII alphanumerics left
/// (e.g. Cyrillic names) get a stable hash-based id so distinct modules never collide.
/// Long paths (> 64 chars) receive a deterministic 8-hex hash suffix to prevent truncation collisions.
pub fn sanitize_id(raw: &str) -> String {
    let mut id = String::with_capacity(raw.len());
    for c in raw.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            id.push(c);
        } else if !id.ends_with('_') {
            id.push('_');
        }
    }
    let id = id.trim_matches(|c| c == '_' || c == '-');
    if !id.chars().any(|c| c.is_ascii_alphanumeric()) {
        let digest = Sha256::digest(raw.as_bytes());
        let hex: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
        return format!("m_{hex}");
    }
    if id.chars().count() > 64 {
        disambiguate_id(id, raw)
    } else {
        id.to_string()
    }
}

fn chrono_like_date() -> String {
    now_rfc3339()[..10].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StorageMode;
    use crate::storage::SubsystemFile;
    use std::collections::BTreeMap;
    use std::time::SystemTime;

    #[test]
    fn test_sanitize_id() {
        assert_eq!(sanitize_id("src/detector"), "src_detector");
        assert_eq!(sanitize_id("packages\\core"), "packages_core");
    }

    #[test]
    fn test_sanitize_id_long_paths_hash_and_boundary_separators() {
        let a = sanitize_id(
            "infra/packages/hermes/plugins/skill-retrieval/tests/test_issue_alpha_case",
        );
        let b =
            sanitize_id("infra/packages/hermes/plugins/skill-retrieval/tests/test_issue_beta_case");
        let sep = sanitize_id(&format!(
            "{}____tail_exceeding_sixty_four_chars",
            "a".repeat(53)
        ));
        assert_ne!(a, b);
        assert!(a.len() <= 64 && b.len() <= 64 && sep.len() <= 64);
        assert!(!sep.contains("__"));
        crate::storage::validate_subsystem_id(&a).unwrap();
        crate::storage::validate_subsystem_id(&sep).unwrap();
    }

    #[test]
    fn test_normalize_index_dedups_ids() {
        let mut index = L0Index {
            subsystems: vec![
                SubsystemInfo {
                    id: "mod_alpha".to_string(),
                    name: "Alpha Old".to_string(),
                    summary: "Heuristic summary".to_string(),
                    l1_path: "subsystems/mod_alpha.md".to_string(),
                    summary_source: SummarySource::Heuristic,
                    files: vec![SubsystemFile {
                        path: "src/a.rs".to_string(),
                        is_entrypoint: true,
                        lines: 10,
                    }],
                    ..SubsystemInfo::default()
                },
                SubsystemInfo {
                    id: "mod_alpha".to_string(),
                    name: "Alpha Enriched".to_string(),
                    summary: "AI summary".to_string(),
                    l1_path: "subsystems/mod_alpha.md".to_string(),
                    summary_source: SummarySource::Llm,
                    files: vec![SubsystemFile {
                        path: "src/a.rs".to_string(),
                        is_entrypoint: true,
                        lines: 10,
                    }],
                    ..SubsystemInfo::default()
                },
            ],
            ..L0Index::default()
        };
        normalize_index(&mut index);
        assert_eq!(index.subsystems.len(), 1);
        assert_eq!(index.subsystems[0].summary_source, SummarySource::Llm);
    }

    #[test]
    fn test_l0_index_json_trailing_newline() {
        let temp_dir = std::env::temp_dir().join(format!(
            "test_l0_newline_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::create_dir_all(&temp_dir);

        let analysis = ProjectAnalysis {
            name: "test-proj".to_string(),
            description: "Test project".to_string(),
            root_dir: temp_dir.clone(),
            project_type: crate::storage::ProjectType::Rust,
            rules: Vec::new(),
            detected_token_map: Default::default(),
            file_cache: None,
            name_source: Default::default(),
            skipped_untracked: Vec::new(),
            root_entrypoints: Vec::new(),
            commands: crate::storage::ProjectCommands::default(),
            detected_modules: Vec::new(),
            workspace_members: Vec::new(),
        };

        let sub = SubsystemInfo {
            id: "core".to_string(),
            name: "Core".to_string(),
            summary: "Core module".to_string(),
            l1_path: "subsystems/core.md".to_string(),
            files: Vec::new(),
            entrypoints: Vec::new(),
            key_files: Vec::new(),
            key_symbols: Vec::new(),
            symbols_digest: None,
            tags: vec!["core".to_string()],
            test_command: None,
            tokens: 100,
            parent: None,
            summary_source: crate::storage::SummarySource::Heuristic,
            summary_model: None,
            needs_review: false,
        };

        // 1. Test generate_knowledge_base
        generate(
            &analysis,
            std::slice::from_ref(&sub),
            &temp_dir.join("kb"),
            &GenerateOptions::default(),
        )
        .expect("generate should succeed");

        let kd = temp_dir.join("kb");
        let l0_path = kd.join("L0_index.json");
        assert!(l0_path.exists());
        let content = fs::read_to_string(&l0_path).expect("read L0_index.json");
        assert!(
            content.ends_with('\n'),
            "generate must produce L0_index.json ending with newline"
        );
        assert!(
            !content.ends_with("\n\n"),
            "L0_index.json should not end with multiple newlines"
        );

        // 2. Test update_knowledge_base
        let mut sub2 = sub.clone();
        sub2.tokens = 150;
        update(&analysis, &[sub2], &kd, None).expect("update should succeed");

        let updated_content = fs::read_to_string(&l0_path).expect("read updated L0_index.json");
        assert!(
            updated_content.ends_with('\n'),
            "update must produce L0_index.json ending with newline"
        );
        assert!(
            !updated_content.ends_with("\n\n"),
            "L0_index.json should not end with multiple newlines"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn l0_index_and_commands_markdown_sort_custom_commands_deterministically() {
        let mut commands = crate::storage::ProjectCommands::default();
        let _: &BTreeMap<String, String> = &commands.custom;
        for key in ["zeta", "alpha", "mid", "beta", "omega"] {
            commands
                .custom
                .insert(key.to_string(), format!("mise run {key}"));
        }
        let analysis = ProjectAnalysis {
            name: "p".to_string(),
            description: String::new(),
            root_dir: std::path::PathBuf::from("."),
            project_type: crate::storage::ProjectType::Rust,
            rules: Vec::new(),
            detected_token_map: Default::default(),
            file_cache: None,
            name_source: Default::default(),
            skipped_untracked: Vec::new(),
            root_entrypoints: Vec::new(),
            commands: commands.clone(),
            detected_modules: Vec::new(),
            workspace_members: Vec::new(),
        };
        let order = ["alpha", "beta", "mid", "omega", "zeta"];
        let assert_sorted = |text: &str, needle: &dyn Fn(&str) -> String| {
            let positions: Vec<usize> = order
                .iter()
                .map(|k| {
                    text.find(&needle(k))
                        .unwrap_or_else(|| panic!("{k} missing"))
                })
                .collect();
            assert!(positions.windows(2).all(|w| w[0] < w[1]), "{text}");
        };
        assert_sorted(&render_commands_markdown(&analysis), &|k| {
            format!("| `{k}` |")
        });
        let index = L0Index {
            commands,
            ..L0Index::default()
        };
        assert_sorted(&render_l0_json(&index).unwrap(), &|k| format!("\"{k}\""));
    }

    fn named_sub(id: &str, summary: &str) -> SubsystemInfo {
        SubsystemInfo {
            id: id.to_string(),
            name: id.to_string(),
            summary: summary.to_string(),
            l1_path: format!("subsystems/{id}.md"),
            files: Vec::new(),
            entrypoints: Vec::new(),
            key_files: Vec::new(),
            key_symbols: Vec::new(),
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

    #[test]
    fn test_update_refreshes_generated_summary_but_keeps_manual_one() {
        let temp_dir = std::env::temp_dir().join("test_update_summary_refresh");
        let _ = fs::remove_dir_all(&temp_dir);
        let analysis = ProjectAnalysis {
            name: "p".to_string(),
            root_dir: temp_dir.clone(),
            description: String::new(),
            project_type: crate::storage::ProjectType::Rust,
            rules: Vec::new(),
            detected_token_map: Default::default(),
            file_cache: None,
            name_source: Default::default(),
            skipped_untracked: Vec::new(),
            root_entrypoints: Vec::new(),
            commands: crate::storage::ProjectCommands::default(),
            detected_modules: Vec::new(),
            workspace_members: Vec::new(),
        };
        let kd = temp_dir.join("kb");
        let old_generated = named_sub(
            "a_cfg",
            "Модуль и компоненты директории `a/cfg.rs` (1 файлов)",
        );
        let manual = named_sub("a_manual", "Hand-written summary");
        generate(
            &analysis,
            &[old_generated, manual],
            &kd,
            &GenerateOptions::default(),
        )
        .unwrap();

        let fresh = [
            named_sub("a_cfg", "Модуль-файл `a/cfg.rs`"),
            named_sub("a_manual", "Модуль-файл `a/manual.rs`"),
        ];
        update(&analysis, &fresh, &kd, None).unwrap();
        let index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        let summary = |id: &str| {
            index
                .subsystems
                .iter()
                .find(|s| s.id == id)
                .unwrap()
                .summary
                .clone()
        };
        assert_eq!(summary("a_cfg"), "Модуль-файл `a/cfg.rs`");
        assert_eq!(summary("a_manual"), "Hand-written summary");
        let _ = fs::remove_dir_all(&temp_dir);
    }

    /// `AGENTS.md` after one generator run over `existing`; a second run must not change it.
    fn regenerated_agents_md(tag: &str, existing: &str) -> String {
        let dir = quiet_root(tag);
        let path = dir.join("AGENTS.md");
        fs::write(&path, existing).unwrap();

        update_or_create_root_agents_md(&dir, "p", StorageMode::Repo).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        update_or_create_root_agents_md(&dir, "p", StorageMode::Repo).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), first, "not idempotent");

        let _ = fs::remove_dir_all(&dir);
        first
    }

    const STALE_SECTION: &str = "## 🗺 Архитектурная карта и навигация (OpenViking L0-L2)\n\n\
        stale pointer\n\n### 📦 Доступные подсистемы:\n- `core` (Core) — Core module\n";

    #[test]
    fn agents_md_keeps_text_around_the_generated_section() {
        let after = "## Release\n\n- tag first\n\n## 🧪 Tests\n\nrun them  \n";
        let out = regenerated_agents_md(
            "agents_around",
            &format!("# Rules\n\nbe brief\n\n{STALE_SECTION}\n{after}"),
        );

        assert!(out.starts_with("# Rules\n\nbe brief\n\n## 🗺 "), "{out}");
        assert!(out.ends_with(&format!(".\n\n{after}")), "{out}");
        assert!(!out.contains("stale pointer"), "{out}");
        assert!(!out.contains("Доступные подсистемы"), "{out}");
        assert_eq!(out.matches("## 🗺 ").count(), 1, "{out}");
    }

    #[test]
    fn agents_md_ignores_headings_inside_code_fences() {
        let before =
            "# Rules\n\n````md\n## 🗺 Архитектурная карта и навигация\n```\nexample\n````\n";
        let section = "## 🗺 Архитектурная карта и навигация\n\n\
            ~~~bash\n# a comment, not a heading\n~~~\n\nstale tail\n";
        let out = regenerated_agents_md(
            "agents_fences",
            &format!("{before}\n{section}\n# Appendix\n"),
        );

        assert!(out.starts_with(before), "{out}");
        assert!(out.ends_with("\n\n# Appendix\n"), "{out}");
        assert!(!out.contains("stale tail"), "{out}");
        assert!(!out.contains("not a heading"), "{out}");
    }

    #[test]
    fn agents_md_appends_the_section_when_the_title_is_only_mentioned() {
        let existing = "# Rules\n\nDo not edit `## 🗺 Архитектурная карта и навигация` by hand.\n";
        let out = regenerated_agents_md("agents_mention", existing);

        assert!(out.starts_with(existing), "{out}");
        assert!(out.contains("MCP-First Protocol"), "{out}");
    }

    #[test]
    fn agents_md_treats_an_unclosed_fence_as_text() {
        let out = regenerated_agents_md(
            "agents_unclosed",
            &format!("# Rules\n\n```\n\n{STALE_SECTION}\n## After\n"),
        );

        assert!(out.ends_with("\n\n## After\n"), "{out}");
        assert!(!out.contains("stale pointer"), "{out}");
        assert_eq!(out.matches("## 🗺 ").count(), 1, "{out}");
    }

    #[test]
    fn agents_md_points_to_the_subsystem_map_instead_of_listing_it() {
        let dir = quiet_root("agents_pointer");
        fs::write(
            dir.join("AGENTS.md"),
            "# Rules\n\n## 🗺 Архитектурная карта и навигация (OpenViking L0-L2)\n\n\
             ### 📦 Доступные подсистемы:\n- `core` (Core) — Core module\n",
        )
        .unwrap();

        for mode in [StorageMode::Repo, StorageMode::Central] {
            update_or_create_root_agents_md(&dir, "p", mode).unwrap();
            let content = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
            assert!(content.starts_with("# Rules\n"), "{content}");
            for hint in [
                "MCP-First Protocol",
                "context_get_subsystems",
                "context_get_subsystem(",
                "context_pack",
                "context_check",
                "mode=\"toc\"",
                "files=[",
                "cursor",
                "--max-lines",
                "\"path\"",
            ] {
                assert!(content.contains(hint), "missing {hint}: {content}");
            }
            assert!(!content.contains("- `core`"), "{content}");
            assert!(!content.contains("Доступные подсистемы"), "{content}");
            // Only a repo-mode base has an index file inside the repository.
            assert_eq!(
                content.contains(".context-init/knowledge/L0_index.md"),
                mode == StorageMode::Repo,
                "{content}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_flags_card_without_frontmatter() {
        let root = split_drift_fixture();
        let kb = root.with_extension("kb_fmt");
        let whole = analyze_at(&root, 1_000_000);
        let subs = crate::analysis::subsystems::build_deterministic(&whole);
        generate(&whole, &subs, &kb, &GenerateOptions::default()).unwrap();
        assert!(audit(&whole, &kb).unwrap().format_issues.is_empty());

        let index = L0Index::load_from_file(&kb.join("L0_index.json")).unwrap();
        let sub = &index.subsystems[0];
        let card = kb.join(&sub.l1_path);
        let text = fs::read_to_string(&card).unwrap();
        let parsed = OkfCard::parse(&text).unwrap();
        fs::write(&card, parsed.body).unwrap();

        let report = audit(&whole, &kb).unwrap();
        assert_eq!(
            report.format_issues,
            vec![format!("{}: missing OKF frontmatter", sub.id)]
        );
    }

    #[test]
    fn audit_flags_newer_generator() {
        let root = split_drift_fixture();
        let kb = root.with_extension("kb_gen");
        let whole = analyze_at(&root, 1_000_000);
        let subs = crate::analysis::subsystems::build_deterministic(&whole);
        generate(&whole, &subs, &kb, &GenerateOptions::default()).unwrap();

        let path = kb.join("L0_index.json");
        let mut index = L0Index::load_from_file(&path).unwrap();
        index.generator = Some(GeneratorStamp {
            version: "99.0.0".into(),
            build: "x".into(),
        });
        index.save_to_file(&path).unwrap();

        let report = audit(&whole, &kb).unwrap();
        assert_eq!(
            report.format_issues,
            vec![format!(
                "generator 99.0.0 is newer than running {}",
                crate::VERSION
            )]
        );
        assert!(version_newer("0.10.0", "0.9.9"));
        assert!(!version_newer("0.3.0", "0.3.0"));
    }

    fn split_drift_fixture() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "test_split_drift_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let src = root.join("crates").join("foo").join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/foo\"]\n",
        )
        .unwrap();
        fs::write(
            root.join("crates").join("foo").join("Cargo.toml"),
            "[package]\nname = \"foo\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(src.join("lib.rs"), "pub mod big;\n").unwrap();
        let body = |prefix: &str, n: usize| -> String {
            let mut out = String::new();
            let mut i = 0;
            while crate::analysis::detector::count_tokens(&out) < n {
                out.push_str(&format!("pub fn {prefix}_{i}() {{}}\n"));
                i += 1;
            }
            out
        };
        fs::write(src.join("big.rs"), body("big", 1200)).unwrap();
        fs::write(src.join("small.rs"), body("small", 300)).unwrap();
        root
    }

    fn analyze_at(root: &Path, threshold: usize) -> ProjectAnalysis {
        crate::analysis::detector::analyze_project_with(
            root,
            &crate::analysis::detector::AnalyzeOptions {
                deep: false,
                with_rtk: false,
                split_threshold_tokens: threshold,
                scope: Default::default(),
                tracked_only: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn test_crate_split_is_clean_added_and_removed_drift() {
        let root = split_drift_fixture();
        let kb = root.with_extension("kb");
        let whole = analyze_at(&root, 1_000_000);
        let subs = crate::analysis::subsystems::build_deterministic(&whole);
        generate(&whole, &subs, &kb, &GenerateOptions::default()).unwrap();

        // Crate grows past the threshold: the child is new, the crate id survives.
        let split = analyze_at(&root, 1000);
        let report = audit(&split, &kb).unwrap();
        assert!(report.missing_in_fs.is_empty(), "{report:?}");
        assert_eq!(
            report.untracked_in_knowledge,
            vec!["crates_foo_big".to_string()]
        );

        let split_subs = crate::analysis::subsystems::build_deterministic(&split);
        let child = split_subs
            .iter()
            .find(|s| s.id == "crates_foo_big")
            .unwrap();
        assert_eq!(child.parent.as_deref(), Some("crates_foo"));
        let (added, _) = update(&split, &split_subs, &kb, None).unwrap();
        assert_eq!(added, 1);
        let report = audit(&split, &kb).unwrap();
        assert!(report.missing_in_fs.is_empty() && report.untracked_in_knowledge.is_empty());
        let index = L0Index::load_from_file(&kb.join("L0_index.json")).unwrap();
        let crate_sub = index
            .subsystems
            .iter()
            .find(|s| s.id == "crates_foo")
            .unwrap();
        assert!(
            !crate_sub.files.iter().any(|f| f.path.ends_with("big.rs")),
            "the crate root no longer packs the split-off module"
        );

        // Crate shrinks back: the child is reported gone and dropped by update.
        let report = audit(&whole, &kb).unwrap();
        assert_eq!(report.missing_in_fs, vec!["crates_foo_big".to_string()]);
        assert!(report.untracked_in_knowledge.is_empty());
        update(&whole, &subs, &kb, None).unwrap();
        let index = L0Index::load_from_file(&kb.join("L0_index.json")).unwrap();
        assert!(index.subsystems.iter().all(|s| s.id != "crates_foo_big"));
        assert!(!kb.join("subsystems/crates_foo_big.md").exists());
        let report = audit(&whole, &kb).unwrap();
        assert!(report.missing_in_fs.is_empty() && report.untracked_in_knowledge.is_empty());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&kb);
    }

    fn quiet_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "test_quiet_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("src/api")).unwrap();
        fs::create_dir_all(root.join("src/store")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"quiet\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main.rs"),
            "mod api;\nmod store;\nfn main() {}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    1\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/store/mod.rs"),
            "pub fn run_store() -> u32 {\n    2\n}\n",
        )
        .unwrap();
        root
    }

    fn deterministic(root: &Path) -> (ProjectAnalysis, Vec<SubsystemInfo>) {
        let analysis = analyze_at(root, 15_000);
        let subs = crate::analysis::subsystems::build_deterministic(&analysis);
        (analysis, subs)
    }

    /// Bytes and mtime of every file under `dir` plus `extra`.
    fn snapshot(dir: &Path, extra: &[&Path]) -> BTreeMap<String, (Vec<u8>, SystemTime)> {
        fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), out);
                } else {
                    out.push(e.path());
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, &mut files);
        files.extend(extra.iter().map(|p| p.to_path_buf()));
        files
            .into_iter()
            .map(|p| {
                let meta = fs::metadata(&p).unwrap();
                (
                    p.to_string_lossy().to_string(),
                    (fs::read(&p).unwrap(), meta.modified().unwrap()),
                )
            })
            .collect()
    }

    fn agents_opts() -> GenerateOptions {
        GenerateOptions {
            agents_md: Some(StorageMode::Repo),
            ..GenerateOptions::default()
        }
    }

    #[test]
    fn update_twice_is_noop() {
        let root = quiet_root("twice");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        let agents = root.join("AGENTS.md");
        let before = snapshot(&kd, &[&agents]);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        assert!(before == snapshot(&kd, &[&agents]), "update rewrote files");
        let _ = fs::remove_dir_all(&root);
    }

    /// [`quiet_root`] with a `src/many` module of 20 files.
    fn many_files_root(tag: &str) -> std::path::PathBuf {
        let root = quiet_root(tag);
        fs::create_dir_all(root.join("src/many")).unwrap();
        for i in 0..20 {
            fs::write(
                root.join(format!("src/many/f{i:02}.rs")),
                format!("pub fn many_{i}() {{}}\n"),
            )
            .unwrap();
        }
        root
    }

    fn assert_card_shows_15_of_20(card: &str) {
        assert_eq!(card.matches("| `src/many/").count(), 15, "{card}");
        assert!(
            card.contains(
                "Показаны ключевые файлы: 15 из 20. \
                 Полный список: `context-init pack src_many --toc`.\n\n"
            ),
            "{card}"
        );
    }

    #[test]
    fn card_shows_key_files_and_counts_the_rest() {
        let root = many_files_root("keyfiles");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        let card = fs::read_to_string(kd.join("subsystems/src_many.md")).unwrap();
        assert_card_shows_15_of_20(&card);
        let freshness = OkfCard::parse(&card).unwrap().frontmatter.freshness;
        assert_eq!(
            (
                freshness.total_entries,
                freshness.sampled_entries,
                freshness.unsampled_entries
            ),
            (20, 15, 5)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_refreshes_base_that_recorded_only_key_files() {
        let root = many_files_root("oldshape");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        let mut capped = subs.clone();
        for s in &mut capped {
            let keys = s.key_files.clone();
            s.files.retain(|f| keys.contains(&f.path));
            s.key_files = s.files.iter().map(|f| f.path.clone()).collect();
        }
        generate(&analysis, &capped, &kd, &agents_opts()).unwrap();

        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        assert_eq!(load_sub(&kd, "src_many").files.len(), 20);
        let card = fs::read_to_string(kd.join("subsystems/src_many.md")).unwrap();
        assert_card_shows_15_of_20(&card);
        let opts = PlanOptions {
            prune: true,
            agents_md: Some(StorageMode::Repo),
        };
        let plan = plan_update(&analysis, &subs, &kd, &opts).unwrap();
        assert!(plan.is_empty(), "{:?}", plan.files);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_keeps_new_src_module_apart_from_same_named_dir() {
        let root = quiet_root("samename");
        let kd = root.join(".context-init/knowledge");
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::write(root.join("tools/gen.rs"), "pub fn gen_tool() {}\n").unwrap();
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();

        fs::create_dir_all(root.join("src/tools")).unwrap();
        fs::write(root.join("src/tools/mod.rs"), "pub fn run_tools() {}\n").unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();

        let index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        for (id, file) in [("tools", "tools/gen.rs"), ("src_tools", "src/tools/mod.rs")] {
            let sub = index.subsystems.iter().find(|s| s.id == id);
            let sub = sub.unwrap_or_else(|| panic!("no subsystem {id}"));
            let paths: Vec<&str> = sub.files.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(paths, [file], "{id}");
        }
        let plan = plan_update(
            &analysis,
            &subs,
            &kd,
            &PlanOptions {
                agents_md: Some(StorageMode::Repo),
                ..PlanOptions::default()
            },
        )
        .unwrap();
        assert!(plan.is_empty(), "second update is not a noop");
        let _ = fs::remove_dir_all(&root);
    }

    /// [`deterministic`] with a split threshold small enough to split `src`.
    fn deterministic_split(root: &Path) -> (ProjectAnalysis, Vec<SubsystemInfo>) {
        let analysis = analyze_at(root, 1_200);
        let subs = crate::analysis::subsystems::build_deterministic(&analysis);
        (analysis, subs)
    }

    #[test]
    fn audit_reports_new_src_dir_next_to_same_named_dir() {
        let root = quiet_root("auditname");
        let kd = root.join(".context-init/knowledge");
        fs::create_dir_all(root.join("tools")).unwrap();
        fs::write(root.join("tools/gen.rs"), "pub fn gen_tool() {}\n").unwrap();
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();

        fs::create_dir_all(root.join("src/tools")).unwrap();
        fs::write(root.join("src/tools/mod.rs"), "pub fn run_tools() {}\n").unwrap();
        let (analysis, _) = deterministic(&root);
        let report = audit(&analysis, &kd).unwrap();
        assert_eq!(report.untracked_in_knowledge, ["src_tools"]);
        assert!(report.missing_in_fs.is_empty(), "{report:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_keeps_entry_matched_through_layout_alias() {
        for prune in [false, true] {
            let root = quiet_root(if prune { "aliasprune" } else { "aliaskeep" });
            let kd = root.join(".context-init/knowledge");
            let big: String = (0..400)
                .map(|i| format!("pub fn gen_{i}() {{}}\n"))
                .collect();
            fs::create_dir_all(root.join("tools")).unwrap();
            fs::write(root.join("tools/gen.rs"), big).unwrap();
            let (analysis, subs) = deterministic_split(&root);
            generate(&analysis, &subs, &kd, &agents_opts()).unwrap();

            fs::rename(root.join("tools/gen.rs"), root.join("src/tools.rs")).unwrap();
            fs::remove_dir(root.join("tools")).unwrap();
            let (analysis, subs) = deterministic_split(&root);
            assert!(subs
                .iter()
                .any(|s| s.id == "src_tools" && s.parent.as_deref() == Some("src")));
            let opts = |prune| PlanOptions {
                agents_md: Some(StorageMode::Repo),
                prune,
            };
            apply_plan(&plan_update(&analysis, &subs, &kd, &opts(prune)).unwrap()).unwrap();

            let index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
            let owners = index
                .subsystems
                .iter()
                .filter(|s| s.files.iter().any(|f| f.path == "src/tools.rs"))
                .count();
            assert_eq!(owners, 1, "prune={prune}");
            for mode in [false, true] {
                let plan = plan_update(&analysis, &subs, &kd, &opts(mode)).unwrap();
                assert!(plan.is_empty(), "prune={prune}: plan({mode}) not empty");
            }
            let report = audit(&analysis, &kd).unwrap();
            assert!(report.missing_in_fs.is_empty(), "{report:?}");
            assert!(report.untracked_in_knowledge.is_empty(), "{report:?}");
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn body_edit_does_not_touch_kb() {
        let root = quiet_root("body");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        let before = snapshot(&kd, &[]);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let api = root.join("src/api/mod.rs");
        fs::write(
            &api,
            "// reworked\npub fn run_api() -> u32 {\n    let x = 40;\n    x + 2\n}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        assert!(before == snapshot(&kd, &[]), "a body edit changed the KB");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn structural_change_bumps_updated_at() {
        let root = quiet_root("bump");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let mut index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        index.updated_at = "2000-01-01".to_string();
        fs::write(
            kd.join("L0_index.json"),
            format!("{}\n", serde_json::to_string_pretty(&index).unwrap()),
        )
        .unwrap();
        fs::write(
            kd.join("L0_index.md"),
            render_l0_markdown(&index, "2000-01-01"),
        )
        .unwrap();

        update(&analysis, &subs, &kd, None).unwrap();
        let after = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        assert_eq!(
            after.updated_at, "2000-01-01",
            "unchanged run keeps the date"
        );

        fs::create_dir_all(root.join("src/extra")).unwrap();
        fs::write(root.join("src/extra/mod.rs"), "pub fn extra() {}\n").unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        let after = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        assert_eq!(after.updated_at, chrono_like_date());
        assert!(
            kd.join("subsystems/src_extra.md").is_file()
                || after.subsystems.iter().any(|s| s.id.contains("extra"))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_keeps_enriched_summary() {
        let root = quiet_root("enriched");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let mut index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        index.subsystems[0].summary = "Ручное описание".to_string();
        let id = index.subsystems[0].id.clone();
        fs::write(
            kd.join("L0_index.json"),
            format!("{}\n", serde_json::to_string_pretty(&index).unwrap()),
        )
        .unwrap();
        update(&analysis, &subs, &kd, None).unwrap();
        let after = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        let sub = after.subsystems.iter().find(|s| s.id == id).unwrap();
        assert_eq!(sub.summary, "Ручное описание");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn agents_md_wording_follows_mode() {
        let dir = quiet_root("wording");
        update_or_create_root_agents_md(&dir, "p", StorageMode::Repo).unwrap();
        let repo = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
        assert!(repo.contains(".context-init/knowledge/"), "{repo}");
        assert!(repo.contains("закоммитьте"), "{repo}");
        assert!(!repo.contains("вне репозитория"), "{repo}");
        update_or_create_root_agents_md(&dir, "p", StorageMode::Central).unwrap();
        let central = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
        assert!(central.contains("вне репозитория"), "{central}");
        assert!(!central.contains("закоммитьте"), "{central}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_keeps_hand_edited_generated_card() {
        let root = quiet_root("handcard");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let card = kd.join("subsystems").join(format!("{}.md", subs[0].id));
        let mut text = fs::read_to_string(&card).unwrap();
        text.push_str("\n## Notes\nhand-written\n");
        fs::write(&card, &text).unwrap();
        update(&analysis, &subs, &kd, None).unwrap();
        assert_eq!(fs::read_to_string(&card).unwrap(), text);
        let _ = fs::remove_dir_all(&root);
    }

    fn git(root: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn git_repo(tag: &str) -> std::path::PathBuf {
        let root = quiet_root(tag);
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        root
    }

    #[test]
    fn snapshot_git_ctx_matches_per_path_git_source() {
        let root = git_repo("snapctx");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        // A draft nobody tracks must not enter the recorded hash.
        fs::write(root.join("src/api/draft.txt"), "draft\n").unwrap();

        let ctx = GitCtx::new(&root);
        for sub in &subs {
            let dir = subsystem_directory(sub);
            assert_eq!(ctx.source(&root, &dir), git_source(&root, &dir), "{dir}");
        }
        assert!(ctx.snapshot().is_some());

        let mut cache = CardCache::new();
        audit_with_cache(&analysis, &kd, &mut cache).unwrap();
        assert_eq!(cache.len(), subs.len());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn generated_l1_cards_parse_as_valid_okf_cards() {
        for root in [git_repo("okf_git"), quiet_root("okf_plain")] {
            let kd = root.join(".context-init/knowledge");
            let (analysis, subs) = deterministic(&root);
            generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
            for sub in &subs {
                let text = fs::read_to_string(kd.join(&sub.l1_path)).unwrap();
                let card = crate::openviking::OkfCard::parse(&text)
                    .unwrap_or_else(|e| panic!("{}: {e:#}\n{text}", sub.id));
                assert!(!card.frontmatter.directory.is_empty(), "{}", sub.id);
                assert!(!card.frontmatter.source.blob_sha.is_empty(), "{}", sub.id);
                assert!(card.body.starts_with("# Подсистема:"), "{}", card.body);
                assert!(
                    card.l0_abstract().contains(sub.summary.trim()),
                    "{}",
                    sub.id
                );
            }
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn update_twice_with_okf_cards_remains_noop() {
        let root = git_repo("okf_noop");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        update(&analysis, &subs, &kd, None).unwrap();
        let before = snapshot(&kd, &[]);
        // HEAD moves, but nothing under any subsystem changes.
        fs::write(root.join("NOTES.md"), "unrelated\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "docs"]);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(before == snapshot(&kd, &[]), "update rewrote cards");
        let _ = fs::remove_dir_all(&root);
    }

    /// `edit -> update -> commit -> update` leaves nothing for `check` to report and writes
    /// nothing the second time.
    #[test]
    fn one_edit_commit_update_cycle_leaves_cards_fresh() {
        let root = git_repo("fresh_cycle");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    41\n}\npub fn added_api() {}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        assert!(
            !plan(&analysis, &subs, &kd).is_empty(),
            "a new symbol is drift"
        );
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(plan(&analysis, &subs, &kd).is_empty());
        git(&root, &["commit", "-q", "-am", "edit api"]);
        let before = snapshot(&kd, &[]);
        let (analysis, subs) = deterministic(&root);
        assert!(plan(&analysis, &subs, &kd).is_empty());
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(
            before == snapshot(&kd, &[]),
            "update after the commit wrote"
        );
        let _ = fs::remove_dir_all(&root);
    }

    fn agent_update(id: &str) -> SummaryUpdate {
        SummaryUpdate {
            id: id.to_string(),
            name: None,
            summary: "Новая сводка".to_string(),
            tags: None,
        }
    }

    fn load_sub(kd: &Path, id: &str) -> SubsystemInfo {
        L0Index::load_from_file(&kd.join("L0_index.json"))
            .unwrap()
            .subsystems
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
    }

    /// `generate` + one agent summary applied to the first subsystem; returns its id.
    fn applied_base(root: &Path) -> String {
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        let id = subs[0].id.clone();
        let n = apply_summaries(
            &analysis,
            &kd,
            &[agent_update(&id)],
            crate::storage::SummarySource::Agent,
            Some("agent"),
            Some(StorageMode::Repo),
        )
        .unwrap();
        assert_eq!(n, 1);
        id
    }

    #[test]
    fn update_adds_the_symbols_digest_to_an_index_without_one() {
        let root = quiet_root("digest_upgrade");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let l0 = kd.join("L0_index.json");
        let mut json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&l0).unwrap()).unwrap();
        for sub in json["subsystems"].as_array_mut().unwrap() {
            sub.as_object_mut().unwrap().remove("symbols_digest");
        }
        fs::write(&l0, serde_json::to_string_pretty(&json).unwrap() + "\n").unwrap();
        let has_digest = || {
            L0Index::load_from_file(&l0)
                .unwrap()
                .subsystems
                .iter()
                .any(|s| s.symbols_digest.is_some())
        };
        assert!(!has_digest());

        assert!(!plan(&analysis, &subs, &kd).is_empty());
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(has_digest());
        assert!(plan(&analysis, &subs, &kd).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn check_reports_a_renamed_field_and_ignores_a_constant_value() {
        let root = quiet_root("members");
        let kd = root.join(".context-init/knowledge");
        let file = root.join("src/api/limits.rs");
        let source = "pub const LIMIT: u8 = 1;\npub struct Run {\n    pub size: u8,\n}\n";
        fs::write(&file, source).unwrap();
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let drift = |text: String| {
            fs::write(&file, text).unwrap();
            let (analysis, subs) = deterministic(&root);
            !plan(&analysis, &subs, &kd).is_empty()
        };
        assert!(!drift(source.replace("= 1", "= 2")), "constant value");
        assert!(drift(source.replace("size", "width")), "renamed field");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_summaries_rerenders_l1_l0_and_agents() {
        let root = quiet_root("apply");
        let kd = root.join(".context-init/knowledge");
        let id = applied_base(&root);
        let card_text = fs::read_to_string(kd.join(format!("subsystems/{id}.md"))).unwrap();
        assert!(card_text.contains("Новая сводка"), "{card_text}");
        let card = OkfCard::parse(&card_text).unwrap();
        assert_eq!(card.frontmatter.generated_by.role, "agent");
        assert_eq!(card.frontmatter.generated_by.model, "agent");
        let l0_md = fs::read_to_string(kd.join("L0_index.md")).unwrap();
        assert!(l0_md.contains("Новая сводка"), "{l0_md}");
        let agents = fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(agents.contains("context_get_subsystems"), "{agents}");
        assert!(!agents.contains("Новая сводка"), "{agents}");
        let sub = load_sub(&kd, &id);
        assert_eq!(sub.summary_source, crate::storage::SummarySource::Agent);
        assert_eq!(sub.summary_model.as_deref(), Some("agent"));
        assert!(!sub.needs_review);
        // Temporaries of cards, L0_index.{md,json} and AGENTS.md are all gone.
        let leftovers: Vec<_> = [kd.join("subsystems"), kd.clone(), root.clone()]
            .iter()
            .flat_map(|d| fs::read_dir(d).unwrap().flatten())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .map(|e| e.path())
            .collect();
        assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_summaries_keeps_card_source_of_stale_card() {
        use crate::git::{check_card_staleness, SystemGitBackend};
        let root = git_repo("apply_stale");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let sub = subs
            .iter()
            .find(|s| s.files.iter().any(|f| f.path == "src/api/mod.rs"))
            .unwrap();
        let card_path = kd.join(&sub.l1_path);
        let source_before = OkfCard::parse(&fs::read_to_string(&card_path).unwrap())
            .unwrap()
            .frontmatter
            .source;
        // Sources move on in a new commit, `update` is not run.
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    7\n}\npub fn more() {}\n",
        )
        .unwrap();
        git(&root, &["commit", "-q", "-am", "edit api"]);
        let stale_before = |text: &str| {
            let card = OkfCard::parse(text).unwrap();
            check_card_staleness(&SystemGitBackend::new(), &root, &card)
                .unwrap()
                .stale
        };
        assert!(stale_before(&fs::read_to_string(&card_path).unwrap()));

        let (analysis, _) = deterministic(&root);
        apply_summaries(
            &analysis,
            &kd,
            &[agent_update(&sub.id)],
            SummarySource::Agent,
            Some("agent"),
            None,
        )
        .unwrap();
        let text = fs::read_to_string(&card_path).unwrap();
        assert!(text.contains("Новая сводка"), "{text}");
        let card = OkfCard::parse(&text).unwrap();
        assert_eq!(card.frontmatter.source, source_before);
        assert!(stale_before(&text), "apply_summaries hid the drift");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_after_apply_keeps_agent_summary() {
        let root = quiet_root("apply_update");
        let kd = root.join(".context-init/knowledge");
        let id = applied_base(&root);
        let card_path = kd.join(format!("subsystems/{id}.md"));
        let card_before = fs::read_to_string(&card_path).unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        let sub = load_sub(&kd, &id);
        assert_eq!(sub.summary, "Новая сводка");
        assert_eq!(sub.summary_source, crate::storage::SummarySource::Agent);
        assert!(!sub.needs_review);
        assert_eq!(fs::read_to_string(&card_path).unwrap(), card_before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_marks_needs_review_on_file_change() {
        let root = quiet_root("apply_review");
        let kd = root.join(".context-init/knowledge");
        let id = applied_base(&root);
        let first_file = load_sub(&kd, &id).files[0].path.clone();
        let dir = root.join(Path::new(&first_file).parent().unwrap());
        fs::write(dir.join("extra.rs"), "pub fn extra() {}\n").unwrap();
        let (analysis, subs) = deterministic(&root);
        let fresh = subs.iter().find(|s| s.id == id).unwrap();
        assert!(fresh.files.iter().any(|f| f.path.ends_with("extra.rs")));
        update(&analysis, &subs, &kd, None).unwrap();
        let sub = load_sub(&kd, &id);
        assert!(sub.needs_review);
        assert_eq!(sub.summary, "Новая сводка");
        assert_eq!(sub.summary_source, crate::storage::SummarySource::Agent);
        let card = fs::read_to_string(kd.join(&sub.l1_path)).unwrap();
        assert!(
            card.contains("Новая сводка") && card.contains("extra.rs"),
            "{card}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_summary_survives_update() {
        let root = quiet_root("manual_v3");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let id = subs[0].id.clone();
        // Hand-edit the summary in both index and card, then downgrade the index to v3.
        let card_path = kd.join(format!("subsystems/{id}.md"));
        let card = fs::read_to_string(&card_path)
            .unwrap()
            .replace(&subs[0].summary, "Ручное описание");
        fs::write(&card_path, &card).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(kd.join("L0_index.json")).unwrap()).unwrap();
        value["schema_version"] = 3.into();
        value.as_object_mut().unwrap().remove("generator");
        for sub in value["subsystems"].as_array_mut().unwrap() {
            let sub = sub.as_object_mut().unwrap();
            sub.remove("summary_source");
            if sub["id"] == id.as_str() {
                sub.insert("summary".into(), "Ручное описание".into());
            }
        }
        fs::write(
            kd.join("L0_index.json"),
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();

        update(&analysis, &subs, &kd, None).unwrap();
        let index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        assert_eq!(index.schema_version, CURRENT_L0_SCHEMA_VERSION);
        assert_eq!(index.generator, Some(GeneratorStamp::current()));
        let sub = index.subsystems.iter().find(|s| s.id == id).unwrap();
        assert_eq!(sub.summary, "Ручное описание");
        assert_eq!(sub.summary_source, crate::storage::SummarySource::Manual);
        assert_eq!(fs::read_to_string(&card_path).unwrap(), card);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_summaries_unknown_id_changes_nothing() {
        let root = quiet_root("apply_unknown");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        let agents = root.join("AGENTS.md");
        let before = snapshot(&kd, &[&agents]);
        let err = apply_summaries(
            &analysis,
            &kd,
            &[agent_update(&subs[0].id), agent_update("nope")],
            crate::storage::SummarySource::Agent,
            Some("agent"),
            Some(StorageMode::Repo),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("nope"), "{err:#}");
        assert!(
            before == snapshot(&kd, &[&agents]),
            "a rejected call wrote files"
        );
        let _ = fs::remove_dir_all(&root);
    }

    /// A rebase or shallow clone leaves cards pointing at a commit this repository no longer
    /// has: the provenance is not content, so nothing is drift and nothing is rewritten.
    #[test]
    fn cards_whose_recorded_commit_vanished_are_left_alone() {
        let root = git_repo("vanished_commit");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        for sub in &subs {
            let path = kd.join(&sub.l1_path);
            let text = fs::read_to_string(&path).unwrap();
            let card = crate::openviking::OkfCard::parse(&text).unwrap();
            let cut = text.replace(&card.frontmatter.source.commit_sha, &"deadbeef".repeat(5));
            fs::write(&path, cut).unwrap();
        }
        let before = snapshot(&kd, &[]);
        assert!(plan(&analysis, &subs, &kd).is_empty());
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(before == snapshot(&kd, &[]), "update rewrote cards");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_update_prune_removes_deleted_root_subsystem_card() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let kd = root.join(".context-init/knowledge");
        let src_a = root.join("crates/alpha/src");
        let src_b = root.join("crates/beta/src");
        fs::create_dir_all(&src_a).unwrap();
        fs::create_dir_all(&src_b).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/alpha\", \"crates/beta\"]\n",
        )
        .unwrap();
        fs::write(
            root.join("crates/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(src_a.join("lib.rs"), "pub fn a() {}\n").unwrap();
        fs::write(
            root.join("crates/beta/Cargo.toml"),
            "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(src_b.join("lib.rs"), "pub fn b() {}\n").unwrap();

        let (analysis, subs) = deterministic(root);
        let gen_opts = GenerateOptions {
            agents_md: Some(StorageMode::Repo),
            ..GenerateOptions::default()
        };
        generate(&analysis, &subs, &kd, &gen_opts).unwrap();

        let card_b = kd.join("subsystems/crates_beta.md");
        assert!(card_b.is_file());
        let agents_text = fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(!agents_text.contains("crates_beta"), "{agents_text}");

        // Delete beta from the project
        fs::remove_dir_all(root.join("crates/beta")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/alpha\"]\n",
        )
        .unwrap();

        let (new_analysis, new_subs) = deterministic(root);
        assert!(!new_subs.iter().any(|s| s.id == "crates_beta"));

        // With prune = false: beta remains in the index (missing_in_fs)
        let stats_no_prune = update_with_options(
            &new_analysis,
            &new_subs,
            &kd,
            Some(StorageMode::Repo),
            false,
        )
        .unwrap();
        assert_eq!(stats_no_prune.pruned, 0);
        let audit_res = audit(&new_analysis, &kd).unwrap();
        assert!(audit_res.missing_in_fs.contains(&"crates_beta".to_string()));
        assert!(card_b.is_file());

        // With prune = true: beta is removed from index and the card is deleted
        let stats_prune =
            update_with_options(&new_analysis, &new_subs, &kd, Some(StorageMode::Repo), true)
                .unwrap();
        assert_eq!(stats_prune.pruned, 1);
        assert!(!card_b.exists(), "card file must be deleted");

        let audit_clean = audit(&new_analysis, &kd).unwrap();
        assert!(
            audit_clean.missing_in_fs.is_empty(),
            "missing_in_fs must be empty: {:?}",
            audit_clean.missing_in_fs
        );
        assert!(
            audit_clean.untracked_in_knowledge.is_empty(),
            "untracked must be empty: {:?}",
            audit_clean.untracked_in_knowledge
        );
        let _ = fs::remove_dir_all(root);
    }

    fn git_out(root: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn update_idempotent_on_root_subsystem_even_when_agents_md_changes() {
        let root = std::env::temp_dir().join(format!(
            "test_root_idemp_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("app.py"), "def run():\n    return 1\n").unwrap();
        fs::write(root.join("main.py"), "from app import run\n").unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);

        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        assert!(
            subs.iter().any(|s| subsystem_directory(s) == "."),
            "expected a '.' root subsystem: {:?}",
            subs.iter().map(subsystem_directory).collect::<Vec<_>>()
        );
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "kb"]);

        // Edit source, run `update` modifying AGENTS.md, commit all, then run `update` again.
        fs::write(root.join("app.py"), "def run():\n    return 2\n").unwrap();
        fs::write(root.join("AGENTS.md"), "# hand edit before update\n").unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "edit + kb + agents"]);

        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        assert_eq!(git_out(&root, &["status", "--porcelain"]), "");
        assert!(plan(&analysis, &subs, &kd).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_twice_keeps_commands_table_byte_identical() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("README.md"), "# Demo\n").unwrap();
        fs::write(
            root.join("mise.toml"),
            "[tasks.zeta]\nrun = \"echo z\"\n\n[tasks.alpha]\nrun = \"echo a\"\n\n\
             [tasks.mid]\nrun = \"echo m\"\n\n[tasks.beta]\nrun = \"echo b\"\n\n\
             [tasks.omega]\nrun = \"echo o\"\n",
        )
        .unwrap();
        let kd = root.join(".context-init/knowledge");
        let commands_path = kd.join("cli/commands.md");

        let (analysis, subs) = deterministic(root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        update(&analysis, &subs, &kd, None).unwrap();
        let first = fs::read(&commands_path).expect("cli/commands.md after first update");

        // Fresh detection rebuilds the command map, as a separate CLI run would.
        let (analysis, subs) = deterministic(root);
        update(&analysis, &subs, &kd, None).unwrap();
        let second = fs::read(&commands_path).expect("cli/commands.md after second update");
        assert_eq!(first, second, "cli/commands.md changed between update runs");

        let text = String::from_utf8(first).unwrap();
        let names: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("| `"))
            .filter_map(|l| l.split('`').next())
            .collect();
        assert_eq!(names, ["alpha", "beta", "mid", "omega", "zeta"]);
    }

    #[test]
    fn commands_file_written_only_when_commands_exist_and_removed_when_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("README.md"), "# Demo\n").unwrap();

        // 1. Generic project without mise tasks -> cli/commands.md must not be created.
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(root);
        assert!(analysis.commands.is_empty());
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        assert!(
            !kd.join("cli/commands.md").exists(),
            "empty cli/commands.md must not be written without commands"
        );
        assert!(!kd.join("cli").exists());

        // 2. Add mise.toml with tasks -> update writes cli/commands.md containing them.
        fs::write(
            root.join("mise.toml"),
            "[tasks.deploy]\nrun = \"echo deploy\"\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(root);
        assert!(!analysis.commands.is_empty());
        update(&analysis, &subs, &kd, None).unwrap();
        let commands_md = fs::read_to_string(kd.join("cli/commands.md"))
            .expect("cli/commands.md must exist when mise.toml has tasks");
        assert!(commands_md.contains("| `deploy` | `mise run deploy` |"));
        assert!(!commands_md.contains("## Стандартные команды жизненного цикла"));
        assert!(!commands_md.contains("## Быстрый запуск"));

        // 3. Remove tasks from mise.toml -> update removes stale cli/commands.md and empty cli/.
        fs::write(root.join("mise.toml"), "[tools]\nnode = \"20\"\n").unwrap();
        let (analysis, subs) = deterministic(root);
        assert!(analysis.commands.is_empty());
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(
            !kd.join("cli/commands.md").exists(),
            "stale cli/commands.md must be removed when commands become empty"
        );
        assert!(!kd.join("cli").exists());

        // 4. Forced generate without commands also skips writing cli/commands.md.
        fs::write(
            root.join("mise.toml"),
            "[tasks.build]\nrun = \"echo build\"\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(root);
        generate(
            &analysis,
            &subs,
            &kd,
            &GenerateOptions {
                force: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(kd.join("cli/commands.md").exists());

        fs::remove_file(root.join("mise.toml")).unwrap();
        let (analysis, subs) = deterministic(root);
        generate(
            &analysis,
            &subs,
            &kd,
            &GenerateOptions {
                force: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!kd.join("cli/commands.md").exists());
    }

    #[test]
    fn generate_and_update_do_not_emit_placeholder_adr() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "pub fn ping() {}\n").unwrap();

        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        assert!(
            !kd.join("adr/0001_initial_architecture.md").exists(),
            "generate must not emit placeholder adr/0001_initial_architecture.md"
        );
        assert!(!kd.join("adr").exists());

        fs::write(root.join("src/lib.rs"), "pub fn ping() -> u8 { 1 }\n").unwrap();
        let (analysis, subs) = deterministic(root);
        update(&analysis, &subs, &kd, None).unwrap();
        assert!(
            !kd.join("adr/0001_initial_architecture.md").exists(),
            "update must not emit placeholder adr/0001_initial_architecture.md"
        );
        assert!(!kd.join("adr").exists());

        // Forced generate also must not emit placeholder ADR.
        generate(
            &analysis,
            &subs,
            &kd,
            &GenerateOptions {
                force: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!kd.join("adr/0001_initial_architecture.md").exists());
        assert!(!kd.join("adr").exists());
    }

    /// `quiet_root` committed together with its generated knowledge base.
    fn committed_kb(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = quiet_root(tag);
        // Two files, so that the card is bound to the directory and not to a single file.
        fs::write(root.join("src/api/util.rs"), "pub fn util() {}\n").unwrap();
        fs::write(
            root.join("mise.toml"),
            "[tasks.deploy]\nrun = \"echo d\"\n\n[tasks.nightly]\nrun = \"echo n\"\n",
        )
        .unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "kb"]);
        (root, kd)
    }

    /// What `update --prune` would change, as `check` reports it: the subsystems whose entry
    /// or card changes, and the new ones.
    fn stale_ids(root: &Path, kd: &Path) -> Vec<String> {
        let (analysis, subs) = deterministic(root);
        let plan = plan(&analysis, &subs, kd);
        let mut ids = plan.changed_ids;
        ids.extend(plan.new_ids);
        ids
    }

    fn plan(analysis: &ProjectAnalysis, subs: &[SubsystemInfo], kd: &Path) -> UpdatePlan {
        let opts = PlanOptions {
            prune: true,
            ..PlanOptions::default()
        };
        plan_update(analysis, subs, kd, &opts).unwrap()
    }

    /// Reverting only `cli/commands.md` after `update` (as agents used to) is drift, and
    /// `update` repairs it: otherwise every later `update` shows the same diff again.
    #[test]
    fn plan_reports_commands_file_that_disagrees_with_the_index() {
        let (root, kd) = committed_kb("commands_drift");
        let commands = kd.join("cli/commands.md");
        let (analysis, subs) = deterministic(&root);
        assert!(plan(&analysis, &subs, &kd).is_empty());

        let text = fs::read_to_string(&commands).unwrap();
        let reverted: Vec<&str> = text.lines().filter(|l| !l.contains("nightly")).collect();
        fs::write(&commands, reverted.join("\n")).unwrap();
        let drift = plan(&analysis, &subs, &kd);
        assert_eq!(drift.project_files, vec!["cli/commands.md"], "{drift:?}");
        fs::remove_file(&commands).unwrap();
        assert_eq!(
            plan(&analysis, &subs, &kd).project_files,
            vec!["cli/commands.md"]
        );

        update(&analysis, &subs, &kd, None).unwrap();
        assert!(plan(&analysis, &subs, &kd).is_empty());
        assert_eq!(git_out(&root, &["status", "--porcelain"]), "");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_counts_only_subsystems_that_changed() {
        let (root, kd) = committed_kb("update_count");
        let (analysis, subs) = deterministic(&root);
        assert!(subs.len() > 1);
        assert_eq!(update(&analysis, &subs, &kd, None).unwrap(), (0, 0));

        // A body edit renders no differently; a new public symbol does.
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    3\n}\npub fn extra_api() {}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        let (added, updated) = update(&analysis, &subs, &kd, None).unwrap();
        let changed = git_out(&root, &["status", "--porcelain", "--", ".context-init"])
            .lines()
            .filter(|l| l.contains("/subsystems/"))
            .count();
        assert!(changed > 0 && changed < subs.len(), "{changed}");
        assert_eq!((added, updated), (0, changed));
        let _ = fs::remove_dir_all(&root);
    }

    /// Somebody else's untracked draft must not leak into the committed knowledge base.
    #[test]
    fn untracked_draft_does_not_make_the_committed_base_stale_elsewhere() {
        let (root, kd) = committed_kb("untracked_draft");
        let draft = root.join("src/api/notes.txt");
        fs::write(&draft, "draft\n").unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    4\n}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        assert_eq!(stale_ids(&root, &kd), Vec::<String>::new(), "before commit");
        git(&root, &["commit", "-q", "-a", "-m", "edit + kb"]);
        assert_eq!(stale_ids(&root, &kd), Vec::<String>::new(), "with draft");

        // Any other checkout of the same commit has no draft.
        fs::remove_file(&draft).unwrap();
        assert_eq!(stale_ids(&root, &kd), Vec::<String>::new(), "without draft");
        let (analysis, subs) = deterministic(&root);
        assert_eq!(update(&analysis, &subs, &kd, None).unwrap(), (0, 0));
        assert_eq!(git_out(&root, &["status", "--porcelain"]), "");
        let _ = fs::remove_dir_all(&root);
    }

    /// ADR 0001: `edit -> update -> commit` stays clean for a file that was still untracked
    /// when `update` ran.
    #[test]
    fn new_untracked_source_stays_fresh_after_it_is_committed() {
        let (root, kd) = committed_kb("untracked_source");
        fs::write(root.join("src/api/extra.rs"), "pub fn extra() {}\n").unwrap();
        assert!(!stale_ids(&root, &kd).is_empty(), "new file must be drift");
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        assert_eq!(stale_ids(&root, &kd), Vec::<String>::new(), "before commit");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "new source + kb"]);
        assert_eq!(stale_ids(&root, &kd), Vec::<String>::new(), "after commit");
        let (analysis, subs) = deterministic(&root);
        assert_eq!(update(&analysis, &subs, &kd, None).unwrap(), (0, 0));
        assert_eq!(git_out(&root, &["status", "--porcelain"]), "");
        let _ = fs::remove_dir_all(&root);
    }

    /// A clone in a directory with another name is the same project: the name recorded in the
    /// knowledge base wins over the directory name.
    #[test]
    fn update_in_a_clone_with_another_directory_name_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.md"), "# A\n").unwrap();
        fs::write(root.join("mise.toml"), "[tasks.deploy]\nrun = \"echo d\"\n").unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &agents_opts()).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "kb"]);

        let clone = dir.path().join("demo-clone");
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                root.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let kd = clone.join(".context-init/knowledge");
        let (analysis, _) = deterministic(&clone);
        assert_eq!(analysis.name, "demo-clone");
        // The pipeline settles the name before the subsystems are built.
        let mut analysis = analysis;
        settle_name(
            &mut analysis,
            &L0Index::load_from_file(&kd.join("L0_index.json"))
                .unwrap()
                .project,
        );
        assert_eq!(analysis.name, "demo");
        let subs = crate::analysis::subsystems::build_deterministic(&analysis);
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        assert_eq!(git_out(&clone, &["status", "--porcelain"]), "");
    }

    /// A name declared by a manifest wins over the recorded one; a name taken from the
    /// directory never does. The remote is not consulted.
    #[test]
    fn declared_name_wins_and_directory_name_never_does() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.md"), "# A\n").unwrap();
        git(&root, &["init", "-q"]);
        git(
            &root,
            &["remote", "add", "origin", "git@example.com:team/demo.git"],
        );
        let (mut analysis, _) = deterministic(&root);
        assert_eq!(analysis.name_source, NameSource::Fallback);
        settle_name(&mut analysis, "recorded-name");
        assert_eq!(analysis.name, "recorded-name");
        assert_eq!(analysis.description, "Проект recorded-name");
        settle_name(&mut analysis, "");
        assert_eq!(
            analysis.name, "recorded-name",
            "an empty record changes nothing"
        );

        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"declared\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let (mut analysis, _) = deterministic(&root);
        assert_eq!(analysis.name_source, NameSource::Declared);
        settle_name(&mut analysis, "recorded-name");
        assert_eq!(analysis.name, "declared");
    }

    /// Planning reads the disk and writes nothing.
    #[test]
    fn plan_update_writes_nothing() {
        let root = quiet_root("plan_pure");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    1\n}\npub fn added() {}\n",
        )
        .unwrap();
        let before = snapshot(&kd, &[]);
        let (analysis, subs) = deterministic(&root);
        let drift = plan(&analysis, &subs, &kd);
        assert!(!drift.is_empty());
        assert_eq!(drift.changed_ids, vec!["src_api"]);
        assert!(before == snapshot(&kd, &[]), "planning wrote");
        apply_plan(&drift).unwrap();
        assert!(plan(&analysis, &subs, &kd).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// Two LLM runs merged in Git leave a card whose title, summary and tags are not the
    /// index's. That is generator output, not a hand edit: its structure must stay
    /// refreshable (the real `agents` and `scripts` cards of `ai-dotfiles` were frozen
    /// forever), and the fields that disagree are kept as the card has them.
    #[test]
    fn card_with_header_from_another_summary_is_still_refreshed() {
        let root = quiet_root("header_card");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let l0 = kd.join("L0_index.json");
        let mut index = L0Index::load_from_file(&l0).unwrap();
        let entry = index
            .subsystems
            .iter_mut()
            .find(|s| s.id == "src_api")
            .unwrap();
        entry.summary = "Сводка из другого запуска.".to_string();
        entry.tags = vec!["other".to_string(), "run".to_string()];
        entry.summary_source = SummarySource::Llm;
        entry.summary_model = Some("local".to_string());
        fs::write(&l0, render_l0_json(&index).unwrap()).unwrap();
        fs::write(
            kd.join("L0_index.md"),
            render_l0_markdown(&index, &index.updated_at),
        )
        .unwrap();
        let card = kd.join("subsystems/src_api.md");
        let before = fs::read_to_string(&card).unwrap();

        // Nothing changed in the sources: the disagreement alone is not drift.
        assert!(plan(&analysis, &subs, &kd).is_empty());

        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    1\n}\npub fn added() {}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        assert_eq!(plan(&analysis, &subs, &kd).changed_ids, vec!["src_api"]);
        update(&analysis, &subs, &kd, None).unwrap();
        let after = fs::read_to_string(&card).unwrap();
        assert_ne!(before, after);
        assert!(after.contains("added"), "{after}");
        assert!(
            after.contains(
                &before
                    .lines()
                    .find(|l| l.contains("Теги"))
                    .unwrap()
                    .to_string()
            ),
            "the card keeps its own tags: {after}"
        );
        assert!(plan(&analysis, &subs, &kd).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// A hand-edited card is kept and is never drift: `update` could not fix it.
    #[test]
    fn hand_edited_card_is_never_drift() {
        let root = quiet_root("hand_drift");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let card = kd.join("subsystems/src_api.md");
        let mut text = fs::read_to_string(&card).unwrap();
        text.push_str("\n## Notes\nhand-written\n");
        fs::write(&card, &text).unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    1\n}\npub fn added() {}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        // The index entry follows the sources, the card stays.
        update(&analysis, &subs, &kd, None).unwrap();
        assert_eq!(fs::read_to_string(&card).unwrap(), text);
        assert!(plan(&analysis, &subs, &kd).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// A run interrupted after the card and before the index leaves the card ahead of the
    /// index; the next run still owns it.
    #[test]
    fn card_written_ahead_of_the_index_is_still_owned() {
        let root = quiet_root("ahead_card");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let old_index = fs::read(kd.join("L0_index.json")).unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    1\n}\npub fn added() {}\n",
        )
        .unwrap();
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        let card = kd.join("subsystems/src_api.md");
        let written = fs::read(&card).unwrap();
        // Roll the index back: the card is now ahead of it.
        fs::write(kd.join("L0_index.json"), old_index).unwrap();
        update(&analysis, &subs, &kd, None).unwrap();
        assert_eq!(fs::read(&card).unwrap(), written);
        assert!(plan(&analysis, &subs, &kd).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    /// An exact id wins over the layout aliases (`src_api` for `api`).
    #[test]
    fn exact_id_wins_over_a_layout_alias() {
        let root = quiet_root("alias_order");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let mut index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        let mut plain = index
            .subsystems
            .iter()
            .find(|s| s.id == "src_api")
            .unwrap()
            .clone();
        plain.id = "api".to_string();
        plain.l1_path = "subsystems/api.md".to_string();
        index.subsystems.push(plain);
        fs::write(kd.join("L0_index.json"), render_l0_json(&index).unwrap()).unwrap();
        let (analysis, subs) = deterministic(&root);
        let drift = plan(&analysis, &subs, &kd);
        // `src_api` still matches itself; the stray `api` is not a detected module.
        assert!(drift.new_ids.is_empty(), "{drift:?}");
        assert_eq!(drift.report.pruned_ids, vec!["api"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rtk_form_and_depth_are_read_from_the_index() {
        let mut index = L0Index::default();
        assert_eq!(recorded_rtk(&index), None);
        assert!(!recorded_deep(&index));
        index.commands.test = Some("cargo test".to_string());
        assert_eq!(recorded_rtk(&index), Some(false));
        index.commands.custom.insert("x".into(), "rtk echo".into());
        assert_eq!(recorded_rtk(&index), Some(true));
        let mut sub = named_sub("a", "s");
        sub.key_symbols = (0..11).map(|i| format!("fn f{i}()")).collect();
        index.subsystems.push(sub);
        assert!(recorded_deep(&index));
    }
}
