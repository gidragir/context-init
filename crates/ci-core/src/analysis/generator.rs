use crate::analysis::subsystems::GENERATED_SUMMARY_PREFIXES;
use crate::analysis::ProjectAnalysis;
use crate::config::StorageMode;
use crate::git::{
    check_frontmatter_staleness_cached, main_checkout_path, DiffNameCache, GitBackend,
    RepoGitSnapshot, SystemGitBackend,
};
use crate::openviking::{CardFreshness, CardFrontmatter, CardGeneratedBy, CardSource, OkfCard};
use crate::storage::{
    now_rfc3339, safe_join, DriftReport, GeneratorStamp, L0Index, ProjectCommands, SubsystemInfo,
    SummarySource, CURRENT_L0_SCHEMA_VERSION,
};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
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

/// Git state shared by every card of one run: one batched [`RepoGitSnapshot`] (`None` outside
/// Git or when it could not be built, falling back to per-card Git calls) and the
/// `git diff --name-only` results per recorded commit.
struct GitCtx {
    backend: SystemGitBackend,
    snapshot: Option<RepoGitSnapshot>,
    diffs: DiffNameCache,
}

impl GitCtx {
    fn new(root: &Path) -> Self {
        let backend = SystemGitBackend::new();
        let snapshot = backend.repo_snapshot(root).ok();
        Self {
            backend,
            snapshot,
            diffs: DiffNameCache::new(),
        }
    }

    /// `source` of a card for `directory` in the current working tree; `None` outside Git.
    fn source(&self, root: &Path, directory: &str) -> Option<CardSource> {
        match &self.snapshot {
            Some(snap) if snap.is_batched() => {
                if snap.unborn_head {
                    return None;
                }
                let dir = Path::new(directory);
                let worktree = snap.blob_sha_for(root, dir).ok()??;
                let tracked = snap.tracked_dir_sha_for(root, dir).ok().flatten();
                let (blob_sha, worktree_sha) = match tracked {
                    Some(tracked) if tracked != worktree => (tracked, Some(worktree)),
                    _ => (worktree, None),
                };
                Some(CardSource {
                    blob_sha,
                    worktree_sha,
                    commit_sha: snap.head_commit.clone(),
                    ..CardSource::default()
                })
            }
            _ => git_source(root, directory),
        }
    }

    /// Same as [`is_git_stale`], reusing the snapshot and the diff cache.
    fn is_git_stale(&mut self, disk: &str, root: &Path) -> bool {
        let Some(snap) = &self.snapshot else {
            return is_git_stale(disk, root);
        };
        OkfCard::parse(disk)
            .ok()
            .and_then(|card| {
                check_frontmatter_staleness_cached(
                    &self.backend,
                    root,
                    snap,
                    &card.frontmatter,
                    &mut self.diffs,
                    false,
                )
                .ok()
            })
            .is_some_and(|report| report.stale)
    }

    /// Upgrades a clean hand-edited directory card's legacy 40-hex git tree `source.blob_sha`
    /// to its 64-hex working-tree SHA-256 without touching the card body or `commit_sha`.
    fn migrate_legacy_dir_blob_sha(&self, disk: &str, root: &Path) -> Option<String> {
        let snap = self.snapshot.as_ref()?;
        if !snap.is_batched() || snap.unborn_head {
            return None;
        }
        let mut card = OkfCard::parse(disk).ok()?;
        let blob = &card.frontmatter.source.blob_sha;
        if card.frontmatter.source.kind != "git"
            || blob.len() != 40
            || !blob.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let norm_dir = crate::storage::normalize_path(&card.frontmatter.directory);
        let dir = Path::new(&norm_dir);
        let is_root = norm_dir.is_empty() || norm_dir == ".";
        if !(is_root || root.join(dir).is_dir()) {
            return None;
        }
        if snap.native_tree_sha(dir) != Some(blob.as_str()) || !snap.is_dir_clean(dir) {
            return None;
        }
        let new_blob = snap.blob_sha_for(root, dir).ok()??;
        if new_blob == *blob {
            return None;
        }
        card.frontmatter.source.blob_sha = new_blob;
        Some(card.to_markdown())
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
            sampled_entries: entries,
            ..CardFreshness::default()
        },
    };
    OkfCard::new(frontmatter, render_subsystem_card(sub, analysis)).to_markdown()
}

/// Card for `sub` with `generated_by` reflecting where its summary came from: `agent`/`llm`
/// for those sources, `role` otherwise; the model is `summary_model` or `none`.
fn render_card_for(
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

/// Content of the card to write for `sub`: the card on disk when it only differs in
/// provenance noise and Git agrees it is current, else a fresh render.
fn card_content(
    card: &Path,
    sub: &SubsystemInfo,
    analysis: &ProjectAnalysis,
    role: &str,
    git: &mut GitCtx,
    cards: &mut CardCache,
) -> String {
    let fresh = render_card_for(sub, analysis, role, git);
    match cached_card(cards, card) {
        // An equal card is kept only while Git agrees it is current: sources committed
        // since `commit_sha` need a restamp even when the blob matches.
        Some(disk) if same_card(disk, &fresh) && !git.is_git_stale(disk, &analysis.root_dir) => {
            disk.to_string()
        }
        _ => fresh,
    }
}

/// Whether the card at `card` is untouched generator output for `sub` (a missing card counts
/// as untouched).
fn card_is_pristine(
    card: &Path,
    sub: &SubsystemInfo,
    analysis: &ProjectAnalysis,
    cards: &mut CardCache,
) -> bool {
    cached_card(cards, card)
        .is_none_or(|disk| is_pristine_card(disk, &render_subsystem_card(sub, analysis)))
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
fn commit_files(files: &[(std::path::PathBuf, String)]) -> Result<()> {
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

/// Whether `disk` is the same card as `fresh` apart from provenance noise: body, directory and
/// source blob must match. Keeps `commit_sha`/`generated_by` stable, so an unchanged tree
/// rewrites nothing even after HEAD moved.
fn same_card(disk: &str, fresh: &str) -> bool {
    match (OkfCard::parse(disk), OkfCard::parse(fresh)) {
        (Ok(a), Ok(b)) => {
            a.body == b.body
                && a.frontmatter.directory == b.frontmatter.directory
                && a.frontmatter
                    .source
                    .records(b.frontmatter.source.generated_sha())
                && a.frontmatter.freshness == b.frontmatter.freshness
        }
        _ => false,
    }
}

/// Whether Git reports the card's directory changed since its recorded commit.
fn is_git_stale(disk: &str, root: &Path) -> bool {
    OkfCard::parse(disk)
        .ok()
        .and_then(|card| {
            crate::git::check_card_staleness(&SystemGitBackend::new(), root, &card).ok()
        })
        .is_some_and(|report| report.stale)
}

/// Whether the card on disk is untouched generator output for `expected_body` (legacy cards
/// without frontmatter are compared whole).
fn is_pristine_card(disk: &str, expected_body: &str) -> bool {
    match OkfCard::parse(disk) {
        Ok(card) => card.body == expected_body.trim(),
        Err(_) => disk.trim() == expected_body.trim(),
    }
}

/// Rewrites `source` of an existing OKF card to the current Git state, keeping its body.
/// Returns whether the file changed. Cards without frontmatter are left alone.
pub fn restamp_card_source(card_path: &Path, root: &Path, directory: Option<&str>) -> Result<bool> {
    let disk = fs::read_to_string(card_path)?;
    let Ok(mut card) = OkfCard::parse(&disk) else {
        return Ok(false);
    };
    let dir = directory
        .map(str::to_string)
        .unwrap_or_else(|| card.frontmatter.directory.clone());
    let Some(source) = GitCtx::new(root).source(root, &dir) else {
        return Ok(false);
    };
    card.frontmatter.source = source;
    write_if_changed(card_path, &card.to_markdown())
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
            fs_module_ids.contains(&sub.id)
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
    for fs_id in fs_module_ids {
        let is_tracked = existing_sub_ids.contains(&fs_id)
            || existing_sub_ids.iter().any(|ex| {
                fs_id == format!("src_{}", ex)
                    || ex == fs_id.trim_start_matches("src_")
                    || ex == &fs_id
            });
        if !is_tracked {
            untracked_in_knowledge.push(fs_id);
        }
    }

    if !commands_file_matches(&base_dir.join(COMMANDS_REL_PATH), &index.commands) {
        format_issues.push(format!(
            "{COMMANDS_REL_PATH}: does not match L0_index.json; run `context-init update` and commit both"
        ));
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
fn version_newer(candidate: &str, running: &str) -> bool {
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

/// Updates the knowledge base and reports the IDs removed as no longer detected.
pub fn update_with_report(
    analysis: &ProjectAnalysis,
    new_subsystems: &[SubsystemInfo],
    knowledge_dir: &Path,
    agents_md: Option<StorageMode>,
    prune: bool,
) -> Result<UpdateReport> {
    let base_dir = knowledge_dir.to_path_buf();
    let l0_path = base_dir.join("L0_index.json");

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

    let mut index = L0Index::load_from_file(&l0_path)?;
    let analysis = &with_settled_name(analysis, &index);
    index.project = analysis.name.clone();
    // One Git snapshot and one read per card for the whole run.
    let mut git = GitCtx::new(&analysis.root_dir);
    let mut cards = CardCache::new();
    let old_entries = persisted_entries(&index)?;
    // What the previous run would have rendered: a card still equal to it is untouched
    // generator output and may be refreshed; anything else was edited by hand or by an agent.
    let old_analysis = ProjectAnalysis {
        commands: index.commands.clone(),
        ..analysis.clone()
    };
    let mut pristine_ids: Vec<String> = Vec::new();
    index.commands = analysis.commands.clone();
    index.entrypoints = analysis.root_entrypoints.clone();
    index.core_rules = analysis.rules.clone();

    let mut added_count = 0;
    let mut new_ids: Vec<String> = Vec::new();
    let mut matched_existing_ids = std::collections::HashSet::new();

    for new_sub in new_subsystems {
        if let Some(existing) = index.subsystems.iter_mut().find(|s| {
            s.id == new_sub.id
                || new_sub.id == format!("src_{}", s.id)
                || s.id == new_sub.id.trim_start_matches("src_")
                || (s.id == "core"
                    && (new_sub.id == "src_core"
                        || new_sub.id == "main"
                        || new_sub.id == "src_main"))
        }) {
            matched_existing_ids.insert(existing.id.clone());
            if let Some(card) = safe_join(&base_dir, &existing.l1_path) {
                if card_is_pristine(&card, existing, &old_analysis, &mut cards) {
                    pristine_ids.push(existing.id.clone());
                }
            }
            merge_detected(existing, new_sub);
        } else {
            new_ids.push(new_sub.id.clone());
            matched_existing_ids.insert(new_sub.id.clone());
            index.subsystems.push(new_sub.clone());
            added_count += 1;
        }
    }

    // Split-off modules whose crate is no longer split are gone, cards included.
    // With prune, preserve absent sources that still exist in the main checkout.
    let mut superseded = Vec::new();
    let mut pruned_count = 0;
    let mut pruned_ids = Vec::new();
    let main_checkout = prune
        .then(|| main_project_path(&analysis.root_dir))
        .flatten();
    let mut main_only_ids = std::collections::HashSet::new();
    if let Some(root) = main_checkout {
        for sub in &index.subsystems {
            if !matched_existing_ids.contains(&sub.id)
                && !subsystem_source_exists(&analysis.root_dir, sub)?
                && subsystem_source_exists(&root, sub)?
            {
                main_only_ids.insert(sub.id.clone());
            }
        }
    }
    index.subsystems.retain(|s| {
        let keep = if prune {
            matched_existing_ids.contains(&s.id) || main_only_ids.contains(&s.id)
        } else {
            s.parent.is_none() || new_subsystems.iter().any(|n| n.id == s.id)
        };
        if !keep {
            superseded.push(s.l1_path.clone());
            pruned_count += 1;
            pruned_ids.push(s.id.clone());
        }
        keep
    });
    let superseded_cards: Vec<_> = superseded
        .iter()
        .filter_map(|l1| safe_join(&base_dir, l1))
        .filter(|card| card.exists())
        .collect();
    normalize_index(&mut index);

    // Existing subsystems whose index entry changed; those with a changed card join below.
    let mut updated_ids: std::collections::HashSet<String> = persisted_entries(&index)?
        .into_iter()
        .filter(|(id, entry)| old_entries.get(id).is_some_and(|old| old != entry))
        .map(|(id, _)| id)
        .collect();

    // Render everything in memory; generator-owned cards only.
    let mut rendered: Vec<(std::path::PathBuf, String)> = Vec::new();
    for sub in &index.subsystems {
        let Some(card) = safe_join(&base_dir, &sub.l1_path) else {
            continue;
        };
        let owned = new_ids.contains(&sub.id) || pristine_ids.contains(&sub.id);
        if owned {
            let content = card_content(&card, sub, analysis, "update", &mut git, &mut cards);
            let on_disk = cached_card(&mut cards, &card);
            if !new_ids.contains(&sub.id) && on_disk != Some(content.as_str()) {
                updated_ids.insert(sub.id.clone());
            }
            rendered.push((card, content));
        } else if let Some(disk) = cached_card(&mut cards, &card) {
            if let Some(migrated) = git.migrate_legacy_dir_blob_sha(disk, &analysis.root_dir) {
                updated_ids.insert(sub.id.clone());
                rendered.push((card, migrated));
            }
        }
    }
    let commands_path = base_dir.join(COMMANDS_REL_PATH);
    let remove_commands = plan_commands_file_update(&commands_path, analysis, &mut rendered);
    let differs =
        |path: &Path, content: &str| fs::read(path).ok().as_deref() != Some(content.as_bytes());
    let l0_md_path = base_dir.join("L0_index.md");
    let changed = !superseded_cards.is_empty()
        || remove_commands
        || pruned_count > 0
        || differs(&l0_path, &render_l0_json(&index)?)
        || differs(&l0_md_path, &render_l0_markdown(&index, &index.updated_at))
        || rendered.iter().any(|(p, c)| differs(p, c));

    if changed {
        index.updated_at = chrono_like_date();
        index.generator = Some(GeneratorStamp::current());
        for (path, content) in &rendered {
            write_if_changed(path, content)?;
        }
        if remove_commands {
            remove_commands_file(&commands_path);
        }
        for card in &superseded_cards {
            let _ = fs::remove_file(card);
        }
        write_if_changed(&l0_path, &render_l0_json(&index)?)?;
        write_if_changed(&l0_md_path, &render_l0_markdown(&index, &index.updated_at))?;
    }

    if let Some(mode) = agents_md {
        update_or_create_root_agents_md(&analysis.root_dir, &analysis.name, mode)?;
    }

    Ok(UpdateReport {
        stats: UpdateStats {
            added: added_count,
            updated: updated_ids.len(),
            pruned: pruned_count,
        },
        pruned_ids,
    })
}

/// `analysis` under the project's settled name, so that a clone in a directory with another
/// name renders the same files. A name declared in a manifest always wins. A name taken from
/// the directory wins only when it is also the repository name in the Git remote (which
/// repairs an index created in an oddly named directory); otherwise the name recorded in the
/// index does.
fn with_settled_name(analysis: &ProjectAnalysis, index: &L0Index) -> ProjectAnalysis {
    let mut analysis = analysis.clone();
    let from_directory =
        analysis.name == crate::analysis::detector::fallback_project_name(&analysis.root_dir);
    if from_directory && !index.project.is_empty() && index.project != analysis.name {
        let url = SystemGitBackend::new().remote_url(&analysis.root_dir);
        let is_repo_name = url.ok().flatten().is_some_and(|url| {
            let url = url.trim().trim_end_matches('/');
            let url = url.strip_suffix(".git").unwrap_or(url);
            url.rsplit(['/', ':', '\\']).next() == Some(analysis.name.as_str())
        });
        if !is_repo_name {
            analysis.name = index.project.clone();
        }
    }
    analysis
}

/// Locate the corresponding project even when analysis starts below the repository root.
fn main_project_path(project: &Path) -> Option<std::path::PathBuf> {
    let project = project.canonicalize().ok()?;
    let root = project
        .ancestors()
        .find(|path| path.join(".git").exists())?;
    let relative = project.strip_prefix(root).ok()?;
    main_checkout_path(root).map(|main| main.join(relative))
}

fn subsystem_source_exists(root: &Path, sub: &SubsystemInfo) -> Result<bool> {
    for relative in sub
        .files
        .iter()
        .map(|file| file.path.as_str())
        .chain(sub.key_files.iter().map(String::as_str))
    {
        if let Some(path) = safe_join(root, relative) {
            if path
                .try_exists()
                .with_context(|| format!("Cannot inspect source {}", path.display()))?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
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
    existing.test_command = new_sub.test_command.clone();
    existing.tokens = new_sub.tokens;
    existing.parent = new_sub.parent.clone();
}

/// [`update`] restricted to one subsystem: merges `fresh` into the index entry with the same
/// id exactly like `update` does, re-renders its L1 card when it is untouched generator
/// output, and refreshes the project-level fields (commands, entrypoints, rules) with
/// `cli/commands.md`, `L0_index.json` and `L0_index.md`. Other subsystems and their cards
/// are left alone. Returns `Ok(false)`, writing nothing, when the index has no such entry
/// (or is missing): the caller must run a full `update` instead.
pub fn update_subsystem(
    analysis: &ProjectAnalysis,
    fresh: &SubsystemInfo,
    knowledge_dir: &Path,
) -> Result<bool> {
    let l0_path = knowledge_dir.join("L0_index.json");
    if !l0_path.is_file() {
        return Ok(false);
    }
    let mut index = L0Index::load_from_file(&l0_path)?;
    let Some(pos) = index.subsystems.iter().position(|s| s.id == fresh.id) else {
        return Ok(false);
    };
    let analysis = &with_settled_name(analysis, &index);
    index.project = analysis.name.clone();
    let old_analysis = ProjectAnalysis {
        commands: index.commands.clone(),
        ..analysis.clone()
    };
    let mut cards = CardCache::new();
    let card = safe_join(knowledge_dir, &index.subsystems[pos].l1_path);
    let pristine = card
        .as_deref()
        .is_some_and(|c| card_is_pristine(c, &index.subsystems[pos], &old_analysis, &mut cards));
    index.commands = analysis.commands.clone();
    index.entrypoints = analysis.root_entrypoints.clone();
    index.core_rules = analysis.rules.clone();
    merge_detected(&mut index.subsystems[pos], fresh);
    normalize_index(&mut index);

    let mut rendered: Vec<(std::path::PathBuf, String)> = Vec::new();
    if let (true, Some(card)) = (pristine, card) {
        let sub = index
            .subsystems
            .iter()
            .find(|s| s.id == fresh.id)
            .context("subsystem vanished from the index")?;
        let mut git = GitCtx::new(&analysis.root_dir);
        let content = card_content(&card, sub, analysis, "update", &mut git, &mut cards);
        rendered.push((card, content));
    }
    let commands_path = knowledge_dir.join(COMMANDS_REL_PATH);
    let remove_commands = plan_commands_file_update(&commands_path, analysis, &mut rendered);
    let differs =
        |path: &Path, content: &str| fs::read(path).ok().as_deref() != Some(content.as_bytes());
    let l0_md_path = knowledge_dir.join("L0_index.md");
    let changed = remove_commands
        || differs(&l0_path, &render_l0_json(&index)?)
        || differs(&l0_md_path, &render_l0_markdown(&index, &index.updated_at))
        || rendered.iter().any(|(p, c)| differs(p, c));
    if changed {
        index.updated_at = chrono_like_date();
        index.generator = Some(GeneratorStamp::current());
        for (path, content) in &rendered {
            write_if_changed(path, content)?;
        }
        if remove_commands {
            remove_commands_file(&commands_path);
        }
        write_if_changed(&l0_path, &render_l0_json(&index)?)?;
        write_if_changed(&l0_md_path, &render_l0_markdown(&index, &index.updated_at))?;
    }
    Ok(true)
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
    let analysis = &with_settled_name(analysis, &index);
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
        files.push((
            analysis.root_dir.join("AGENTS.md"),
            render_root_agents_md(&analysis.root_dir, &analysis.name, mode),
        ));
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
        for file in &sub.files {
            let badge = if file.is_entrypoint {
                "⭐ Точка входа"
            } else {
                "Исходный код"
            };
            md.push_str(&format!("| `{}` | {} |\n", file.path, badge));
        }
        md.push('\n');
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

fn plan_commands_file_update(
    commands_path: &Path,
    analysis: &ProjectAnalysis,
    rendered: &mut Vec<(std::path::PathBuf, String)>,
) -> bool {
    if analysis.commands.is_empty() {
        return commands_path.exists();
    }
    rendered.push((
        commands_path.to_path_buf(),
        render_commands_markdown(analysis),
    ));
    false
}

/// Whether `cli/commands.md` lists exactly `commands`, as recorded in the index next to it.
/// Judged against the index and not a fresh analysis, so the verdict does not depend on the
/// machine (`rtk` prefix). The header is skipped: it repeats index fields `update` keeps.
fn commands_file_matches(commands_path: &Path, commands: &ProjectCommands) -> bool {
    let disk = fs::read_to_string(commands_path).ok();
    if commands.is_empty() {
        return disk.is_none();
    }
    disk.is_some_and(|text| {
        let text = crate::storage::normalize_line_endings(&text);
        let tables = text.find("\n## ").map_or("", |at| &text[at..]);
        tables.trim_end() == render_command_tables(commands).trim_end()
    })
}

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
    let content = render_root_agents_md(root, project_name, mode);
    write_if_changed(&root.join("AGENTS.md"), &content)?;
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
fn render_root_agents_md(root: &Path, project_name: &str, mode: StorageMode) -> String {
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
Без доступа к MCP (субагенты, скрипты): `rtk context-init pack <subsystem_id> --compress --max-lines 200` (`--toc`, `--files <f> --no-compress`, `--cursor \"cur_...\"`) и `rtk context-init check --compact`.\n\n\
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
        content
    } else {
        let mut initial = format!(
            "# Инструкции для ИИ-агентов в проекте {}\n\nДанный проект настроен для автономной работы ассистентов.",
            project_name
        );
        initial.push_str(&map_content);
        initial
    }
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
    fn snapshot_git_ctx_matches_legacy_source_shas_and_staleness() {
        let root = git_repo("snapctx");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        // Dirty one source so staleness differs between subsystems.
        let first = subs[0]
            .files
            .first()
            .map(|f| f.path.clone())
            .expect("subsystem with files");
        let mut text = fs::read_to_string(root.join(&first)).unwrap();
        text.push_str("\n// dirty\n");
        fs::write(root.join(&first), text).unwrap();

        let mut ctx = GitCtx::new(&root);
        assert!(ctx.snapshot.is_some());
        for sub in &subs {
            let dir = subsystem_directory(sub);
            assert_eq!(ctx.source(&root, &dir), git_source(&root, &dir), "{dir}");
            let disk = fs::read_to_string(kd.join(&sub.l1_path)).unwrap();
            assert_eq!(
                ctx.is_git_stale(&disk, &root),
                is_git_stale(&disk, &root),
                "{}",
                sub.id
            );
        }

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

    #[test]
    fn one_edit_commit_update_cycle_leaves_cards_fresh() {
        use crate::git::{check_card_staleness, SystemGitBackend};
        let root = git_repo("fresh_cycle");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    41\n}\n",
        )
        .unwrap();
        // `update` on the dirty tree first (blob already describes the edit), then commit.
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        git(&root, &["commit", "-q", "-am", "edit api"]);
        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();
        for sub in &subs {
            let text = fs::read_to_string(kd.join(&sub.l1_path)).unwrap();
            let card = crate::openviking::OkfCard::parse(&text).unwrap();
            let report = check_card_staleness(&SystemGitBackend::new(), &root, &card).unwrap();
            assert!(!report.stale, "{} stale after update: {report:?}", sub.id);
        }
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

    #[test]
    fn update_restamps_cards_whose_recorded_commit_vanished() {
        use crate::git::{check_card_staleness, SystemGitBackend};
        let root = git_repo("vanished_commit");
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        // A rebase or shallow clone leaves cards pointing at a commit this repo no longer has.
        for sub in &subs {
            let path = kd.join(&sub.l1_path);
            let text = fs::read_to_string(&path).unwrap();
            let card = crate::openviking::OkfCard::parse(&text).unwrap();
            let cut = text.replace(&card.frontmatter.source.commit_sha, &"deadbeef".repeat(5));
            fs::write(&path, cut).unwrap();
        }
        update(&analysis, &subs, &kd, None).unwrap();
        for sub in &subs {
            let text = fs::read_to_string(kd.join(&sub.l1_path)).unwrap();
            let card = crate::openviking::OkfCard::parse(&text).unwrap();
            let report = check_card_staleness(&SystemGitBackend::new(), &root, &card).unwrap();
            assert!(!report.stale, "{} stale: {report:?}", sub.id);
        }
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

    fn stamp_40hex_hand_edited_card(
        root: &Path,
        kd: &Path,
        sub: &SubsystemInfo,
    ) -> std::path::PathBuf {
        let card_path = kd.join(&sub.l1_path);
        let text = fs::read_to_string(&card_path).unwrap();
        let mut card = crate::openviking::OkfCard::parse(&text).unwrap();
        let dir = card.frontmatter.directory.clone();
        let spec = if dir == "." {
            "HEAD^{tree}".to_string()
        } else {
            format!("HEAD:{dir}")
        };
        let native_sha = git_out(root, &["rev-parse", &spec]);
        assert_eq!(native_sha.len(), 40);
        card.frontmatter.source.blob_sha = native_sha;
        card.body = format!("# Подсистема: {}\n\nCustom human notes.\n", sub.name);
        fs::write(&card_path, card.to_markdown()).unwrap();
        card_path
    }

    #[test]
    fn update_migrates_clean_hand_edited_40hex_dir_card_without_touching_body() {
        use crate::git::{check_card_staleness, SystemGitBackend};
        let root = quiet_root("migrate_clean_40hex");
        fs::write(root.join("src/api/extra.rs"), "pub fn extra() {}\n").unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "kb"]);

        let target = subs
            .iter()
            .find(|s| subsystem_directory(s) == "src/api")
            .unwrap();
        let card_path = stamp_40hex_hand_edited_card(&root, &kd, target);
        let original_commit =
            crate::openviking::OkfCard::parse(&fs::read_to_string(&card_path).unwrap())
                .unwrap()
                .frontmatter
                .source
                .commit_sha;
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "legacy 40hex card"]);

        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();

        let migrated_text = fs::read_to_string(&card_path).unwrap();
        let migrated = crate::openviking::OkfCard::parse(&migrated_text).unwrap();
        assert!(
            migrated.body.contains("Custom human notes."),
            "{}",
            migrated.body
        );
        assert_eq!(migrated.frontmatter.source.blob_sha.len(), 64);
        assert_eq!(migrated.frontmatter.source.commit_sha, original_commit);
        let report = check_card_staleness(&SystemGitBackend::new(), &root, &migrated).unwrap();
        assert!(!report.stale, "{report:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_does_not_migrate_dirty_hand_edited_40hex_dir_card() {
        use crate::git::{check_card_staleness, SystemGitBackend};
        let root = quiet_root("migrate_dirty_40hex");
        fs::write(root.join("src/api/extra.rs"), "pub fn extra() {}\n").unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "kb"]);

        let target = subs
            .iter()
            .find(|s| subsystem_directory(s) == "src/api")
            .unwrap();
        let card_path = stamp_40hex_hand_edited_card(&root, &kd, target);
        let old_sha = crate::openviking::OkfCard::parse(&fs::read_to_string(&card_path).unwrap())
            .unwrap()
            .frontmatter
            .source
            .blob_sha;
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "legacy 40hex card"]);

        // Dirty a source file inside the tracked directory before running `update`.
        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    99\n}\n",
        )
        .unwrap();

        let (analysis, subs) = deterministic(&root);
        update(&analysis, &subs, &kd, None).unwrap();

        let after =
            crate::openviking::OkfCard::parse(&fs::read_to_string(&card_path).unwrap()).unwrap();
        assert_eq!(after.frontmatter.source.blob_sha, old_sha);
        assert_eq!(after.frontmatter.source.blob_sha.len(), 40);
        let report = check_card_staleness(&SystemGitBackend::new(), &root, &after).unwrap();
        assert!(report.stale, "{report:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_idempotent_on_root_subsystem_even_when_agents_md_changes() {
        use crate::git::{check_card_staleness, SystemGitBackend};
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
        for sub in &subs {
            let card = crate::openviking::OkfCard::parse(
                &fs::read_to_string(kd.join(&sub.l1_path)).unwrap(),
            )
            .unwrap();
            let report = check_card_staleness(&SystemGitBackend::new(), &root, &card).unwrap();
            assert!(!report.stale, "{} stale: {report:?}", sub.id);
        }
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
    fn update_subsystem_skips_and_removes_empty_commands_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::write(root.join("scripts/hello.sh"), "#!/bin/sh\necho hi\n").unwrap();
        fs::write(
            root.join("mise.toml"),
            "[tasks.test]\nrun = \"sh scripts/hello.sh\"\n",
        )
        .unwrap();

        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        assert!(kd.join("cli/commands.md").exists());

        fs::remove_file(root.join("mise.toml")).unwrap();
        let (analysis, subs) = deterministic(root);
        let sub = subs.first().expect("subsystem must exist");
        assert!(update_subsystem(&analysis, sub, &kd).unwrap());
        assert!(!kd.join("cli/commands.md").exists());
        assert!(!kd.join("cli").exists());

        // Subsequent update_subsystem with no commands keeps cli/commands.md absent.
        assert!(update_subsystem(&analysis, sub, &kd).unwrap());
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

    /// Ids of the subsystems whose card Git reports stale.
    fn stale_ids(root: &Path, kd: &Path) -> Vec<String> {
        let index = L0Index::load_from_file(&kd.join("L0_index.json")).unwrap();
        index
            .subsystems
            .iter()
            .filter(|s| is_git_stale(&fs::read_to_string(kd.join(&s.l1_path)).unwrap(), root))
            .map(|s| s.id.clone())
            .collect()
    }

    /// Reverting only `cli/commands.md` after `update` (as agents used to) must not pass
    /// `check`: otherwise every later `update` shows the same diff again.
    #[test]
    fn audit_reports_commands_file_that_disagrees_with_the_index() {
        let (root, kd) = committed_kb("commands_drift");
        let commands = kd.join("cli/commands.md");
        let (analysis, subs) = deterministic(&root);
        assert!(audit(&analysis, &kd).unwrap().format_issues.is_empty());

        let text = fs::read_to_string(&commands).unwrap();
        let reverted: Vec<&str> = text.lines().filter(|l| !l.contains("nightly")).collect();
        fs::write(&commands, reverted.join("\n")).unwrap();
        let issues = audit(&analysis, &kd).unwrap().format_issues;
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].starts_with("cli/commands.md:"), "{issues:?}");
        fs::remove_file(&commands).unwrap();
        assert_eq!(audit(&analysis, &kd).unwrap().format_issues.len(), 1);

        update(&analysis, &subs, &kd, None).unwrap();
        assert!(audit(&analysis, &kd).unwrap().format_issues.is_empty());
        assert_eq!(git_out(&root, &["status", "--porcelain"]), "");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn update_counts_only_subsystems_that_changed() {
        let (root, kd) = committed_kb("update_count");
        let (analysis, subs) = deterministic(&root);
        assert!(subs.len() > 1);
        assert_eq!(update(&analysis, &subs, &kd, None).unwrap(), (0, 0));

        fs::write(
            root.join("src/api/mod.rs"),
            "pub fn run_api() -> u32 {\n    3\n}\n",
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
        let (analysis, subs) = deterministic(&clone);
        assert_eq!(analysis.name, "demo-clone");
        update(&analysis, &subs, &kd, Some(StorageMode::Repo)).unwrap();
        assert_eq!(git_out(&clone, &["status", "--porcelain"]), "");
        assert!(update_subsystem(&analysis, &subs[0], &kd).unwrap());
        assert_eq!(git_out(&clone, &["status", "--porcelain"]), "");
    }

    /// An index created in an oddly named directory is repaired where the directory carries
    /// the repository name, or as soon as a manifest declares a name.
    #[test]
    fn update_repairs_a_recorded_name_that_is_not_the_repository_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.md"), "# A\n").unwrap();
        git(&root, &["init", "-q"]);
        let kd = root.join(".context-init/knowledge");
        let (analysis, subs) = deterministic(&root);
        generate(&analysis, &subs, &kd, &GenerateOptions::default()).unwrap();
        let l0 = kd.join("L0_index.json");
        let mut index = L0Index::load_from_file(&l0).unwrap();
        index.project = "20-chore-branch".to_string();
        fs::write(&l0, render_l0_json(&index).unwrap()).unwrap();

        let updated_name = || {
            let (analysis, subs) = deterministic(&root);
            update(&analysis, &subs, &kd, None).unwrap();
            L0Index::load_from_file(&l0).unwrap().project
        };
        assert_eq!(updated_name(), "20-chore-branch", "nothing to trust more");
        let url = "git@example.com:team/demo.git";
        git(&root, &["remote", "add", "origin", url]);
        assert_eq!(updated_name(), "demo");
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"declared\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        assert_eq!(updated_name(), "declared");
    }
}
